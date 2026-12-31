//! `ae reseat <session> <agent> --using <profile[@client]> [--stop-unknown]`:
//! move ONE seat to another profile, in place — or, with `profile@client`, to a
//! profile on another account of the same harness, for a pair the human's
//! GLOBAL config approves under `[client_pairs]`.
//!
//! The pain, measured across this fleet: a seat whose vendor quota dies is lost
//! WITH ITS CONTEXT. The only way on was a fresh spawn under a new name plus a
//! handover written by hand, and the seat's slot, pane, name and history stayed
//! bound to a tool that can no longer answer.
//!
//! This moves the SAME seat: same slot, same pane, same name, same records. The
//! successor arrives on another tool and is handed ae's own account of the seat
//! — the seed pack `ae brief --seat` renders, the predecessor's last turns
//! included — as its first turn.
//!
//! IT DOES THE FULL ROUND. A seat whose tool is still running is STOPPED IN
//! PLACE first — same pane id, same pane options, same scrollback, the shell
//! left idle in the session's recorded working copy — and only then moved. A
//! seat that is already gone takes exactly the path it took before.
//!
//! The stop is never silent and never guessed: [`stop_running_tool`] owns its
//! rule. Past it the seat must still pass
//! [`crate::seat_relaunch::prove_dead`] — the same owner, asked with this
//! verb's word, so the two commands refuse for the same reasons in the same
//! order.
//!
//! The order is the contract, and everything before the stop is undone by
//! doing nothing:
//!
//! 1. the argv, the session, the caller, the seat and the profile resolve —
//!    a pair through the spawn's own approval and adapter gate
//!    ([`crate::session_launch::approved_pair`]) — and no state is written;
//! 2. under the session's lifecycle lock, a running tool is stopped and the
//!    stop is recorded; then the seat is proven dead;
//! 3. the seed pack is built (it reads the seat's recorded first message,
//!    which step 4 removes) and published as `seed.<agent>.md`;
//! 4. every per-slot launch file goes, so the successor's `_run` has no stale
//!    first message, no stale sid file and no start marker to resume from;
//! 5. the meta rows move in ONE guarded replacement;
//! 6. the pane line is pasted and the new tool observed;
//! 7. past the lock: the tool's own launch turn, then the seed.
//!
//! Three crash windows, all named and all recoverable by hand: between the
//! stop and 4 the seat still records the OLD profile and its pane is at a
//! shell, so `relaunch` brings it back on the tool it had; between 4 and 5 the
//! same is true with the launch files gone; between 5 and 6 the meta names the
//! NEW profile and the pane sits at its shell, which is exactly what
//! `relaunch` finishes.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::autoreseat::{CauseClass, Fate, LongLimitGap};
use crate::forkid::{Opened, Verdict};
use crate::harness_state::HarnessState;
use crate::inventory::ServerId;
use crate::procs::{self, Descendancy};
use crate::seat_relaunch::{Proven, RESEAT_VERB, Started, Target};
use crate::session_launch::SeatWait;
use crate::session_tmux::Op;
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::telegram::bridge::Census;
use crate::time::Timestamp;
use crate::tmux::ObservedPaneProbe;
use crate::tool::{RefreshReads, ToolKind};
use crate::tracked::{self, EventFields};
use crate::transport;

#[cfg(test)]
#[path = "reseat/agylimit_reason2_spec.rs"]
mod agylimit_reason2_spec;
#[cfg(test)]
#[path = "reseat/agylimit_reason_spec.rs"]
mod agylimit_reason_spec;
#[cfg(test)]
#[path = "reseat/agylimit_spec.rs"]
mod agylimit_spec;
#[path = "reseat/choice.rs"]
mod choice;
#[cfg(test)]
#[path = "reseat/copy_race_tests.rs"]
mod copy_race_tests;
#[cfg(test)]
#[path = "reseat/frozen_stop_tests.rs"]
mod frozen_stop_tests;
#[cfg(test)]
#[path = "reseat/limitmuse_spec.rs"]
mod limitmuse_spec;
#[cfg(test)]
#[path = "reseat/long_limit_tests.rs"]
mod long_limit_tests;
#[cfg(test)]
#[path = "reseat/muse_gap_tests.rs"]
mod muse_gap_tests;
#[path = "reseat/request.rs"]
pub mod request;
#[cfg(test)]
#[path = "reseat/shellmark_spec.rs"]
mod shellmark_spec;

/// The usage line.
pub const RESEAT_USAGE: &str = "Usage: ae reseat <session> <agent> --using <profile[@client]> [--fast|--no-fast] [--no-slim] [--stop-unknown]\n  ae reseat <session> <agent> --fast|--no-fast|--no-slim [--stop-unknown]\n  ae reseat <session> <agent> --conversation <id>[@<login>] [--using <profile[@client]>] [--stop-unknown]";

/// The event action a reseat records, whatever its outcome.
pub(crate) const RESEAT_ACTION: &str = "reseat";

/// The outcome words of every record a reseat writes AFTER the seat's meta
/// moved: the move whose tool started, and the two whose tool did not. The
/// stop record is written before the move and begins with none of them.
const MOVED: &str = "reseated ";
const NOT_SEEN: &str = "pasted, tool not seen";
const STOPPED_AFTER: &str = "tool stopped after the reseat";

/// Whether a `reseat` record's summary says the seat now records another
/// profile.
#[must_use]
pub(crate) fn moved_seat(summary: &str) -> bool {
    [MOVED, NOT_SEEN, STOPPED_AFTER]
        .iter()
        .any(|outcome| summary.starts_with(outcome))
}

/// How long the stop waits for the pane to come back to an idle shell.
const STOP_POLLS: u32 = 50;

/// The pause between those polls — 50 x 200ms is the 10s bound the docs state.
const STOP_POLL: Duration = Duration::from_millis(200);

// The gap between the two frame readings the stop takes, shared with the
// trust answer. ONE reading is not enough: between a tool receiving Enter and
// drawing its spinner the box is empty and no turn is drawn yet, and a single
// frame in that gap reads IDLE for a seat that has just been given work.
use crate::deliver::FRAME_GAP;

/// How long the stop waits for the pane's send-lock.
///
/// Short, and its own refusal, because this is asked while the session's
/// lifecycle lock is already held: a delivery in flight is a reason to come
/// back, never a reason to hold a session out of its own lifecycle.
const SEND_LOCK_WAIT: Duration = Duration::from_secs(5);

/// The argv, validated.
struct Parsed {
    session: String,
    agent: String,
    /// The BARE profile the seat moves to — never carries `@`.
    profile: String,
    /// The `[clients]` label of a `--using profile@client` move: the account
    /// the profile runs on instead of its own. `None` is a bare move, which
    /// leaves the seat on the profile's own account.
    client: Option<String>,
    /// The codex service tier `--fast` or `--no-fast` chose, with the flag as
    /// typed for its refusal; `None` keeps whatever the seat records.
    tier: Option<(crate::meta::Tier, &'static str)>,
    /// Clear a worker's slim row in the same move as the new profile.
    no_slim: bool,
    /// The profile and client were not typed: [`recorded_profile`] filled in
    /// the pair the seat records, so the admission read must still show it.
    implicit: bool,
    stop: StopPolicy,
    /// Who asked for the move, which decides the gates it takes ([`Route`]).
    route: Route,
    /// A requested move's binding: the seat it was queued for, proven again
    /// under the lifecycle lock before anything is checked, copied or
    /// stopped; `None` for every other route.
    bound: Option<Binding>,
    /// A limit episode's move, which may end the seat's background tasks on a
    /// long limit (#304); `None` for every other stop.
    long_limit: Option<LongLimit>,
    /// The watchdog's choice, bound again under the lifecycle lock.
    expect: Option<AutomaticMove>,
    /// What the move reports to its caller beside its ending: the background
    /// tasks the stop ended, and the launch token a finished move minted.
    ended: std::cell::RefCell<Reported>,
}

/// Who asked for a move determines its policy, guards and stop proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    /// `ae reseat` by a human or a seat: a new choice.
    Manual,
    /// The auto reseat leg's own move.
    Automatic,
    /// The orchestrator seat's own queued request, run by the watchdog after
    /// its turn ([`request`]).
    Requested,
    /// The orchestrator seat's move of a seat of ANOTHER session
    /// ([`run_as_orchestrator`]): a human's reseat in every gate, stopped
    /// only on a proven vendor limit, and only where the conversation travels.
    Dispatched,
    /// A lead of another session moves the orchestrator at a standing limit.
    Peer,
}

impl Route {
    /// The automatic policy: the observed choice (#269), the pair (#305), the
    /// lead floor (#309) and the orchestrator's model policy. A requested move
    /// IS a choice, and none of them binds it.
    const fn automatic_policy(self) -> bool {
        matches!(self, Self::Automatic)
    }

    /// The orchestrator's guards: chat admission, a readable journal, a
    /// conversation that travels, and the strict resume record. Every move the
    /// watchdog makes of the orchestrator's seat takes them.
    const fn orchestrator_guarded(self) -> bool {
        matches!(self, Self::Automatic | Self::Requested | Self::Peer)
    }

    /// Both late reads use the same rule. Only a queued request by the seat
    /// itself waits for open exchanges.
    fn journal_hold(self, dir: &Path, seat: (&str, &str, &str)) -> Option<String> {
        use crate::autoreseat::leg;
        if matches!(self, Self::Automatic | Self::Peer) {
            leg::orchestrator_ledger(dir).err()
        } else {
            leg::orchestrator_exchange(dir, seat).map(|what| format!("{} ({what})", leg::IN_FLIGHT))
        }
    }
}

/// The seat a requested move was queued for: its session's uuid, its slot,
/// its agent and the launch that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    pub(crate) uuid: String,
    pub(crate) slot: String,
    pub(crate) agent: String,
    pub(crate) launch: String,
}

impl Binding {
    /// What in the records `bytes` no longer matches, or `None` when the seat
    /// is still the incarnation that asked.
    pub(crate) fn changed(&self, bytes: &[u8]) -> Option<String> {
        let value = |key: &str| crate::lifecycle::meta_value(bytes, key);
        let uuid = value("session_id");
        if crate::archive::canonical_uuid(&uuid) != self.uuid {
            return Some(format!("the session's uuid is now '{uuid}'"));
        }
        let seated = value(&format!("seat.{}", self.slot));
        if seated != self.agent {
            return Some(format!("slot {} now seats '{seated}'", self.slot));
        }
        let launch = value(&format!("launch_id.{}", self.slot));
        if launch != self.launch {
            return Some(format!(
                "'{}' restarted since the request (launch {launch})",
                self.agent
            ));
        }
        // The orchestrator's guards (no fresh start among them) bind only an
        // orchestrator session: a request outlives no role.
        if crate::meta::meta_agent_role(bytes) != crate::meta::MetaAgentRole::Role {
            return Some("the session no longer records the orchestrator role".to_owned());
        }
        None
    }
}

/// [`Parsed::ended`]: what a watchdog caller reads back after the move.
#[derive(Debug, Default)]
pub(crate) struct Reported {
    /// The titles of the background tasks the stop ended.
    pub(crate) tasks: Vec<String>,
    /// `launch_id.<slot>` of the incarnation a move that ended
    /// [`Ended::Moved`] started, as it read back right after publishing it;
    /// the incarnation its continuation turn is decided for (#218 2c).
    pub(crate) minted: Option<String>,
    /// The launch publication gave its continuation to the watchdog.
    pub(crate) orchestrator_continuation: bool,
    /// An INPUT, not a report: `true` only for the command line's own argv
    /// ([`parse`]), the one caller a Busy refusal may name `--stop-unknown`
    /// to. On the manual route this also distinguishes a typed reseat from
    /// an in-place restart when advising how to end background work.
    pub(crate) cli: bool,
    /// An INPUT too: the conversation that `--conversation` names.
    pub(crate) choice: Option<choice::Word>,
    /// The slot stamped on the pane that runs a choice, empty outside ae.
    pub(crate) slot: String,
    /// Past the stop and before the publication: whether a tool was stopped.
    pub(crate) left: Option<bool>,
}

/// A limit episode's automatic move, as its stop reads it to end a seat's
/// background tasks (#304).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LongLimit {
    /// The episode's key, epoch seconds.
    pub(crate) key: i64,
    /// When the attempt making the move opened, epoch seconds: a client's
    /// input on the pane since then was no part of the judgement that opened it.
    pub(crate) opened: i64,
}

/// Which frames the stop may end a running tool on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopPolicy {
    /// Only a frame proven idle on both readings. A refresh asks for it: a seat
    /// on its usage limit could not answer the checkpoint.
    Idle,
    /// A frame proven idle, or proven on the vendor's usage limit over an
    /// empty box, on both readings.
    Proven,
    /// `--stop-unknown`: a frame ae cannot read too. It lifts the UNKNOWN
    /// refusal, and a BUSY one only on the watchdog's frozen witness
    /// ([`frozen_stop`]); every other frame that reads BUSY is refused with or
    /// without it.
    Unknown,
    /// As `Proven`, and [`crate::autoreseat::quiet_pair`] over the two readings
    /// proves the stop too. The auto reseat leg's own route for a resume's
    /// urgent seat: no flag reaches it.
    QuietStart,
    /// Only a frame proven on the vendor's usage limit over an empty box, on
    /// both readings: two idle readings are not enough, and a seat whose tool
    /// is not running shows no limit at all. The orchestrator seat's move of
    /// another session's seat and the peer move back: no flag reaches it.
    Limit,
}

const NEEDS_PROFILE: &str = "Error: reseat needs --using <profile>.";

/// Say why the words are not a move. A move that lacks only its profile also gets the one
/// ae would take, or the first reset. Nothing moves by it.
fn refuse_words(
    root: &Path,
    tail: &[String],
    line: &str,
    now: Timestamp,
    err: &mut impl Write,
) -> io::Result<u8> {
    writeln!(err, "{line}")?;
    let mut names = tail.iter().filter(|word| !word.starts_with('-'));
    if line == NEEDS_PROFILE
        && let (Some(session), Some(agent)) = (names.next(), names.next())
        && crate::session_launch::name::is_session_name(session)
        && let Some(advice) = crate::autoreseat::leg::room_advice(root, session, agent, now)
    {
        writeln!(err, "{advice}")?;
    }
    if line != RESEAT_USAGE {
        writeln!(err, "{RESEAT_USAGE}")?;
    }
    Ok(EXIT_USAGE)
}

/// Parse `<session> <agent> --using <profile>`.
///
/// The flag may sit anywhere, as `spawn`'s does, because that is where a hand
/// puts it. Anything else beginning with `-` is refused rather than swallowed
/// as a name.
fn parse(tail: &[String]) -> Result<Parsed, String> {
    let mut names: Vec<&str> = Vec::new();
    let mut profile = String::new();
    let mut stop = StopPolicy::Proven;
    let mut tier = None;
    let mut no_slim = false;
    let mut choice = None;
    let mut words = tail.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            // Anywhere, like `--using`, because that is where a hand puts it.
            "--stop-unknown" => stop = StopPolicy::Unknown,
            "--no-slim" => no_slim = true,
            flag if flag == crate::spawn::TIER_FAST || flag == crate::spawn::TIER_STANDARD => {
                tier = crate::spawn::set_tier(tier, flag)?;
            }
            "--using" => {
                let Some(value) = words.next() else {
                    return Err("Error: --using needs a profile name.".to_owned());
                };
                profile.clone_from(value);
            }
            "--conversation" => {
                choice::word(words.next().map_or("", String::as_str), &mut choice)?;
            }
            flag if flag.starts_with("--conversation=") => {
                choice::word(&flag["--conversation=".len()..], &mut choice)?;
            }
            flag if flag.starts_with("--using=") => {
                flag["--using=".len()..].clone_into(&mut profile);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("Error: unknown flag '{flag}'."));
            }
            name => names.push(name),
        }
    }
    let [session, agent] = names.as_slice() else {
        return Err(RESEAT_USAGE.to_owned());
    };
    if choice.is_some() && no_slim {
        return Err("Error: --conversation takes no --no-slim.".to_owned());
    }
    if choice.is_some() && tier.is_some() {
        return Err("Error: --conversation takes no --fast or --no-fast.".to_owned());
    }
    if profile.is_empty() && tier.is_none() && choice.is_none() && !no_slim {
        return Err(NEEDS_PROFILE.to_owned());
    }
    // A tier-only move names no profile: [`recorded_profile`] fills in the one
    // the seat records, with its client, before anything is admitted.
    if profile.is_empty() {
        return Ok(Parsed {
            session: (*session).to_owned(),
            agent: (*agent).to_owned(),
            profile,
            client: None,
            tier,
            no_slim,
            implicit: true,
            stop,
            route: Route::Manual,
            bound: None,
            long_limit: None,
            expect: None,
            ended: std::cell::RefCell::new(Reported {
                cli: true,
                choice,
                ..Reported::default()
            }),
        });
    }
    if profile.contains(':') {
        crate::compose::SeatRequest::parse(&profile)
            .map_err(|why| format!("global config: {profile}: {why}"))?;
    }
    // Only a profile can carry a separate client override.
    let Some((profile, client)) = crate::session_launch::split_profile_client(&profile) else {
        return Err(format!(
            "Error: --using '{profile}' is not <profile> or <profile>@<client> (e.g. --using opus56x@cc-work)."
        ));
    };
    Ok(Parsed {
        session: (*session).to_owned(),
        agent: (*agent).to_owned(),
        profile,
        client,
        tier,
        no_slim,
        implicit: false,
        stop,
        route: Route::Manual,
        bound: None,
        long_limit: None,
        expect: None,
        ended: std::cell::RefCell::new(Reported {
            cli: true,
            choice,
            ..Reported::default()
        }),
    })
}

/// What the carry question answered, and what the audit line says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Carried {
    /// Not a carry question at all — a tool change, a move inside one account,
    /// a seat with no conversation, or a tool whose store ae has not measured.
    /// SILENT: this move behaves exactly as it did before carrying existed, and
    /// says nothing new on either stream or in its record.
    No,
    /// The conversation's files are in the new account.
    Yes,
    /// They are, and the new account's own older or differing copies of them
    /// were ARCHIVED first: moved aside, never deleted, into one directory of
    /// this move that the record names.
    Archived { count: usize, dir: PathBuf },
    /// The carry was live and REFUSED, or a conversation that was to be kept
    /// could not be. The move still happens — a fresh conversation and the
    /// seed pack — and this is what it could not do.
    Seeded(String),
    /// The SAME tool in the SAME account resumes the conversation on another
    /// model or effort ([`keeps`]): nothing travelled, nothing was left.
    Kept,
    /// The tool was to resume it, and works in another conversation.
    Elsewhere,
    /// A person named this conversation, which was `copied` or lies there.
    Chosen { copied: bool },
}

impl Carried {
    /// The word the reseat record carries, empty when there was no question.
    fn word(&self) -> String {
        match self {
            Self::No => String::new(),
            Self::Archived { count, dir } => format!(
                "{}, archived {} in {}",
                Fate::Carried.word(),
                crate::carry::files(*count),
                dir.display()
            ),
            Self::Seeded(why) => format!("{} ({why})", Fate::Seeded.word()),
            Self::Chosen { .. } => "chosen".to_owned(),
            Self::Yes | Self::Kept | Self::Elsewhere => self.fate().word().to_owned(),
        }
    }

    /// What became of the conversation, in the one vocabulary a caller of the
    /// verb journals it in.
    const fn fate(&self) -> Fate {
        match self {
            Self::Yes | Self::Archived { .. } | Self::Chosen { copied: true } => Fate::Carried,
            Self::Kept | Self::Chosen { copied: false } => Fate::Kept,
            Self::Elsewhere => Fate::Elsewhere,
            Self::No | Self::Seeded(_) => Fate::Seeded,
        }
    }

    /// The word the record files the old account's conversation id under. A
    /// CARRIED conversation is not left behind — it is the SAME one, continuing
    /// in the other account — so calling it `prior` would make a durable record
    /// say the opposite of what happened. Every other arm really did leave one.
    fn field(&self) -> &'static str {
        match self {
            Self::Yes | Self::Archived { .. } | Self::Kept | Self::Chosen { .. } => "conversation",
            Self::No | Self::Seeded(_) | Self::Elsewhere => "prior",
        }
    }

    /// Does the seat go on in the conversation it had? Archiving on the way
    /// changes what the record says, never what the move does.
    fn travelled(&self) -> bool {
        self.fate() != Fate::Seeded
    }
}

/// Does a record name the seat's conversation at all?
///
/// A STOP does not. Which binary was ended in which pane, and which move it
/// belongs to, is the whole of that event: a conversation id is not a fact
/// about stopping a tool. It matters most where the move is about to CARRY,
/// because the stop is written before the verdict — any word it chose for that
/// conversation would be a guess, and `prior` would be the wrong one, naming a
/// conversation that is about to continue in another account as abandoned.
/// Deferring the record instead is not open: it must be durable at the moment
/// the pane is proven back at its shell.
#[derive(Debug, Clone, Copy)]
enum Mentions {
    Conversation,
    NothingOfIt,
}

/// Does this move's conversation travel? `None` is every silent arm.
///
/// Reads the seat's recorded account rather than re-resolving the profile it is
/// leaving: for a retained conversation the RECORD is what names the store, and
/// re-deriving it here could send the copy looking in a home this seat never
/// used.
fn carry_plan(
    locked: &[u8],
    slot: &str,
    moving: &Moving,
    id: &str,
    work_dir: &str,
) -> Option<crate::carry::Plan> {
    let recorded = crate::meta::Meta::parse(&String::from_utf8_lossy(locked))
        .roster()
        .iter()
        .find(|row| row.slot == slot)
        .map(|row| row.config_home.clone())?;
    let (crate::meta::RecordedConfigHome::Path(from)
    | crate::meta::RecordedConfigHome::Implicit(from)) = recorded
    else {
        return None;
    };
    let account = moving.account.as_ref()?;
    let from_binary = crate::lifecycle::meta_value(locked, &format!("agent_bin.{slot}"));
    crate::carry::plan(&crate::carry::Move {
        from_binary: &from_binary,
        to_binary: &moving.binary,
        tool: moving.tool,
        id,
        work_dir: Path::new(work_dir),
        from: Some(&from),
        to: Some(&account.path),
    })
}

/// One KEEP question's inputs: the seat's recorded rows (raw, empty when
/// absent) and its recorded profile resolved now, beside the new profile's.
struct Keep<'a> {
    from_binary: &'a str,
    to_binary: &'a str,
    tool: ToolKind,
    id: &'a str,
    from_home: &'a str,
    from_base: &'a str,
    to_home: Option<(&'a str, Option<&'a str>)>,
    from_command: Option<&'a str>,
    to_command: &'a str,
    /// A tier move onto the profile and client the seat already runs: its
    /// commands keep when they are byte-equal, a model flag or not.
    same_seat_tier: bool,
}

/// Does this move KEEP the seat's conversation? PURE. The same binary and
/// recorded account (path, mode and implicit base), an id the tool's resume
/// takes, and commands equal under [`crate::launch_cmd::keep_commands`].
fn keeps(keep: &Keep<'_>) -> bool {
    !keep.from_binary.is_empty()
        && keep.from_binary == keep.to_binary
        && crate::launch::id_probeable(keep.id)
        && same_account(keep.from_home, keep.from_base, keep.to_home)
        && keep.from_command.is_some_and(|from| {
            crate::launch_cmd::keep_commands(from, keep.to_command, keep.tool)
                || (keep.same_seat_tier && from == keep.to_command)
        })
}

/// PURE: is the account a move resolves (`to`: its `config_home` row and
/// base) the one the seat records (`from_home`, `from_base`) — path, mode and
/// implicit base alike?
fn same_account(from_home: &str, from_base: &str, to: Option<(&str, Option<&str>)>) -> bool {
    use crate::meta::RecordedConfigHome;
    let Some((to_home, to_base)) = to else {
        return false;
    };
    let recorded = RecordedConfigHome::parse(from_home);
    let base_matches = match recorded {
        RecordedConfigHome::Path(_) => from_base.is_empty() && to_base.is_none(),
        RecordedConfigHome::Implicit(_) => !from_base.is_empty() && to_base == Some(from_base),
        _ => false,
    };
    base_matches && recorded.record_value().as_deref() == Some(to_home)
}

/// PURE: does a move to the seat's OWN profile ask for the client the seat
/// already records — the "nothing to move" half beside the profile compare?
///
/// A bare request asks for the profile's own account: that is where a seat
/// recording no client already is, and where a seat whose client row ae
/// cannot read is refused exactly as before. Only a seat recording a USABLE
/// label is somewhere else, so a bare move returns it home. A pair asks for
/// exactly its label.
fn same_client(asked: Option<&str>, recorded: &crate::meta::RecordedClient) -> bool {
    use crate::meta::RecordedClient;
    match (asked, recorded) {
        (None, RecordedClient::Label(_))
        | (Some(_), RecordedClient::Missing | RecordedClient::Invalid) => false,
        (None, RecordedClient::Missing | RecordedClient::Invalid) => true,
        (Some(asked), RecordedClient::Label(label)) => asked == label,
    }
}

/// The command the seat's recorded profile resolves to NOW, exactly as `_run`
/// resolves it — a recorded client override included — or `None`, a refused
/// labeled seat included ([`source_command`]).
fn recorded_command(dir: &Path, bytes: &[u8], seated: &crate::meta::RosterEntry) -> Option<String> {
    source_command(dir, bytes, seated).ok().flatten()
}

/// [`recorded_command`] with the refusal kept: a LABELED spawned seat is judged
/// by the one gate every start of it takes
/// ([`crate::run::pair_judge::labeled_spawned_command`], the global config
/// alone), and its refusal is the `Err`. The move's admission refuses on it
/// BEFORE anything is stopped, because the dead proof after the stop reads the
/// seat through the same gate and must never be the first to refuse.
///
/// # Errors
///
/// The labeled-seat refusal clause, for the caller's `Error: … Nothing was
/// reseated.` frame.
fn source_command(
    dir: &Path,
    bytes: &[u8],
    seated: &crate::meta::RosterEntry,
) -> Result<Option<String>, String> {
    if let Some(admission) =
        crate::run::composed::recover(bytes, &seated.slot, crate::doors::home().as_deref())?
    {
        return Ok(Some(admission.request.interactive().as_str().to_owned()));
    }
    if crate::run::pair_judge::is_labeled_spawned(seated) {
        return crate::run::pair_judge::labeled_spawned_command(
            bytes,
            seated,
            crate::doors::home().as_deref(),
        )
        .map(|command| Some(command.as_str().to_owned()));
    }
    let Ok(cfg) = identity_config(dir, bytes) else {
        return Ok(None);
    };
    let Some(profile) = seated.profile.as_deref() else {
        return Ok(None);
    };
    Ok(crate::run::read_seat_command(
        &cfg,
        profile,
        &seated.name,
        &seated.slot,
        &seated.client,
        crate::doors::home().as_deref(),
    )
    .ok()
    .map(|command| command.as_str().to_owned()))
}

/// The model and effort each profile sets, for the line naming a kept move.
fn kept_change(from: &str, to: &str, tool: ToolKind) -> String {
    let crate::tool::KeepSpec::Measured { model_flags, .. } = tool.adapter().resume.keep else {
        return String::new();
    };
    let model = |cmd| crate::launch_cmd::sole_flag_value(cmd, model_flags).unwrap_or_default();
    let effort = |cmd| crate::launch_cmd::effort_flag(cmd, tool).map_or("default", |l| l.word());
    let (was, now) = ((model(from), effort(from)), (model(to), effort(to)));
    format!(
        " (model {} -> {}, effort {} -> {})",
        was.0, now.0, was.1, now.1
    )
}

/// Where this seat's seed is published — beside the meta, 0600, and KEPT after
/// a successful move: it is what a human re-sends by hand when the turn did not
/// land, and what tells a later reader what the successor was told.
///
/// The name goes through the same sanitiser a slot does, for the same reason:
/// this is a FILENAME COMPONENT, and the agent it is built from is read back
/// out of a pane option and a hand-editable meta rather than re-validated
/// against the agent grammar here. ONE owner, so the path this publishes and
/// the path a refusal tells a human to `cat` cannot disagree.
fn seed_file(dir: &Path, agent: &str) -> PathBuf {
    dir.join(format!("seed.{}.md", crate::launch::safe_slot(agent)))
}

/// Who ran this, read ONCE: the caller rule, the self-reseat refusal and the
/// event's actor are three questions about the same pane.
#[derive(Default)]
struct Caller {
    /// `$TMUX_PANE`, when this ran inside tmux at all.
    pane: Option<String>,
    /// `@ae_agent` — the display ref a record names. Empty for a plain shell,
    /// which the record renders as `human`, exactly as `relaunch` does.
    display: String,
}

/// THE CALLER RULE. `Err` is the refusal, `Ok` the caller.
///
/// After the two proven cross-session routes, a stamped seat may reseat
/// only inside its own session. A plain shell
/// carries no stamp and may reseat any session, because the human is who this
/// verb is for: the moment a lead's own quota dies, no agent of that session
/// can run anything. A pane with ONE of the two stamps is neither, so it is
/// refused: ae's own `_watchdog` and `_events` panes carry only a name.
fn caller_of(session: &str, stamped: &mut String) -> Result<Caller, String> {
    let pane = crate::doors::calling_pane_id();
    let Some((viewer, _)) = crate::observe_calling_pane().require()? else {
        return Ok(Caller {
            pane,
            display: String::new(),
        });
    };
    let half = |what: String| {
        let next = "Run it from a shell outside ae. Nothing was changed.";
        let line = format!("Error: this pane carries {what}, so ae cannot tell who asks. {next}");
        Err(line)
    };
    let name = viewer.agent.clone().unwrap_or_default();
    let slot = viewer.slot.clone().unwrap_or_default();
    let display = match (name.is_empty(), slot.is_empty()) {
        (true, true) => {
            return Ok(Caller {
                pane,
                display: name,
            });
        }
        (true, false) => return half(format!("the ae slot {slot} but no agent name")),
        (false, true) => return half(format!("the agent name {name} but no ae slot")),
        (false, false) => name,
    };
    stamped.clone_from(&slot);
    match viewer.session.as_deref() {
        Some(name) if name == session => Ok(Caller { pane, display }),
        Some(name) => Err(format!(
            "Error: this pane is slot {slot} of '{name}', and reseat works on the caller's own \
             session only — run it from '{session}', or from a shell outside ae."
        )),
        None => Err(format!(
            "Error: this pane carries ae slot {slot} but tmux did not say which session it is in \
             — ae will not reseat '{session}' for a caller it cannot place."
        )),
    }
}

/// Resolve `agent` to a seat of `session`.
///
/// Deliberately NOT `relaunch`'s resolver: that one refuses every session but
/// the caller's, and this verb's caller may be a shell in none. The refusal
/// that matters here is [`caller_refusal`], already made.
pub(crate) fn resolve(dir: &Path, agent: &str, session: &str) -> Result<Target, String> {
    let (resolved, server): (tracked::Resolved, ServerId) =
        tracked::resolve_on(agent, session, dir)
            .map_err(|why| tracked::ResolveError::message(&why))?;
    if !resolved.session.is_empty() && resolved.session != session {
        return Err(format!(
            "Error: '{agent}' is on session '{}', not '{session}'.",
            resolved.session
        ));
    }
    Ok(Target {
        agent: if resolved.agent.is_empty() {
            agent.to_owned()
        } else {
            resolved.agent
        },
        slot: resolved.slot,
        pane: resolved.pane,
        server,
    })
}

/// The profiles a seat of the session at `dir` may be moved to: the global
/// file its meta records plus the origin's overlay — never the orchestrator
/// seat's own overlay, exactly as `read_seat` has it, because reading it here
/// would offer a profile the launch would then refuse.
///
/// # Errors
///
/// The identity config's own refusal.
pub(crate) fn identity_config(
    dir: &Path,
    bytes: &[u8],
) -> Result<crate::config::IdentityConfig, String> {
    let value = |key: &str| crate::lifecycle::meta_value(bytes, key);
    let global = value("config");
    let local = crate::config::local_overlay(dir, &value("origin"));
    let orchestrator_seat = local.as_deref().is_some_and(|path| {
        dir.parent()
            .and_then(Path::parent)
            .is_some_and(|home| crate::meta::is_seat_overlay(path, home))
    });
    crate::config::read_identity(
        (!global.is_empty()).then(|| Path::new(&global)),
        (!orchestrator_seat).then_some(local.as_deref()).flatten(),
    )
    .map_err(|why| why.to_string())
}

/// The one-line warning for `profile` when it has no auto-reseat exit off its
/// account, from the same two files a move reads: the session's recorded global
/// config (its switch and map) and the layered identity (its profiles).
///
/// A `profile@client` move passes the command its pair resolved to, and the
/// verdict judges the account THAT command selects.
fn cover_warning(dir: &Path, bytes: &[u8], profile: &str, pair: Option<&str>) -> Option<String> {
    let cfg = identity_config(dir, bytes).ok()?;
    let global = crate::lifecycle::meta_value(bytes, "config");
    let settings = crate::autoreseat::settings((!global.is_empty()).then(|| Path::new(&global)));
    let home = crate::doors::home();
    match pair {
        None => crate::autoreseat::leg::cover_warning(&cfg, &settings, profile, home.as_deref()),
        Some(command) => crate::autoreseat::leg::cover_warning_through(
            &cfg,
            &settings,
            profile,
            &crate::config::IdentityConfig::resolved_snapshot(command),
            home.as_deref(),
        ),
    }
}

/// The new profile resolved to the two facts the meta records.
///
/// The SAME resolution `crate::run::read_seat` makes for a seat that records no
/// client override, so a profile this verb accepts is one `_run` can launch —
/// asked BEFORE anything is written, because a profile that does not lex is a
/// refusal and not a half-moved seat.
fn resolve_profile(dir: &Path, bytes: &[u8], profile: &str, agent: &str) -> Result<Moving, String> {
    let cfg = identity_config(dir, bytes)?;
    let home = crate::doors::home();
    let command = cfg
        .command(profile, home.as_deref())
        .map_err(|why| why.to_string())?;
    let Some(command) = command.filter(|command| !command.as_str().trim().is_empty()) else {
        return Err(format!(
            "profile '{profile}' is not configured on this machine — '{agent}' cannot be moved to it"
        ));
    };
    let parsed = crate::launch_cmd::lex_simple_command(command.as_str())
        .map_err(|why| format!("profile '{profile}' is not one simple command — {why}"))?;
    // NO tool-class judgement here, deliberately: a seat may be moved to
    // exactly the profiles a LAUNCH accepts, and the launch asks the adapter
    // rows for its behaviour rather than refusing a binary it does not know.
    let configured = crate::birth::configured(&command, parsed.tool(), profile);
    Ok(Moving {
        origin: Vec::new(),
        canonical: None,
        account: account_of(&command, parsed.tool(), home.as_deref()),
        tool: parsed.tool(),
        pin: crate::launch_cmd::model_flag_value(command.as_str(), parsed.tool()),
        base: crate::launch_cmd::config_home_resolution(
            &command,
            parsed.tool(),
            &crate::run::env_lookup,
        )
        .base,
        binary: parsed.binary,
        command: command.as_str().to_owned(),
        pair: None,
        conflict: None,
        configured,
    })
}

/// A `profile@client` move resolved to the facts the meta records — or the
/// refusal, every one of them before anything is stopped.
///
/// The gate is the spawn's own ([`crate::session_launch::approved_pair`]):
/// the session's recorded GLOBAL config alone, approval before existence, the
/// same-known-adapter gate and the first-start store proof. Then the ACCOUNT:
/// a pair whose account ae cannot name is refused here, because the move
/// publishes that account with the client in one replacement and a client
/// without its account is no identity at all.
fn resolve_pair(
    local: Option<&Path>,
    bytes: &[u8],
    profile: &str,
    label: &str,
    agent: &str,
) -> Result<Moving, String> {
    let global = crate::lifecycle::meta_value(bytes, "config");
    let home = crate::doors::home();
    let ((command, parsed), conflict) = crate::session_launch::approved_pair(
        (!global.is_empty()).then(|| Path::new(&global)),
        agent,
        profile,
        label,
        home.as_deref(),
        "Nothing was reseated.",
        || Some(resolve_profile(local?, bytes, profile, agent).ok()?.command),
    )?;
    let Some(account) = account_of(&command, parsed.tool(), home.as_deref()) else {
        return Err(format!(
            "Error: --using '{profile}@{label}': ae cannot name the account '{label}' selects for \
             '{profile}', so the move cannot record it. Nothing was reseated."
        ));
    };
    let configured = crate::birth::configured(&command, parsed.tool(), profile);
    Ok(Moving {
        origin: Vec::new(),
        canonical: None,
        account: Some(account),
        tool: parsed.tool(),
        pin: crate::launch_cmd::model_flag_value(command.as_str(), parsed.tool()),
        base: crate::launch_cmd::config_home_resolution(
            &command,
            parsed.tool(),
            &crate::run::env_lookup,
        )
        .base,
        binary: parsed.binary,
        command: command.as_str().to_owned(),
        pair: Some(label.to_owned()),
        conflict: local.and(conflict),
        configured,
    })
}

fn direct_move(bytes: &[u8], parsed: &Parsed) -> Result<Moving, String> {
    let global = crate::meta::sole_value(bytes, "config")
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .filter(|value| !value.is_empty())
        .ok_or("missing global config for composed seat")?;
    let proof = crate::run::composed::admit(
        &parsed.profile,
        Some(Path::new(global)),
        crate::doors::home().as_deref(),
    )?;
    let request = proof.request;
    let command = request.interactive();
    let simple =
        crate::launch_cmd::lex_simple_command(command.as_str()).map_err(|why| why.to_string())?;
    Ok(Moving {
        origin: Vec::new(),
        canonical: Some(request.word().to_owned()),
        tool: request.tool(),
        pin: request.model().map(str::to_owned),
        binary: simple.binary,
        command: command.as_str().to_owned(),
        base: crate::launch_cmd::config_home_resolution(
            command,
            request.tool(),
            &crate::run::env_lookup,
        )
        .base,
        account: Some(proof.store),
        pair: request.client().map(str::to_owned),
        conflict: None,
        configured: crate::birth::configured(command, request.tool(), request.word()),
    })
}

/// The new profile's recorded facts.
struct Moving {
    conflict: Option<Box<crate::run::pair_judge::AccountConflict>>,
    canonical: Option<String>,
    /// Source facts observed at admission for moves involving a direct word.
    origin: Vec<Option<Vec<u8>>>,
    tool: ToolKind,
    /// The model its `--model` flag pins, when it pins one.
    pin: Option<String>,
    binary: String,
    /// The command it resolves to.
    command: String,
    /// The command’s HOME also selects shared skills for explicit accounts.
    base: crate::launch_cmd::Resolved,
    /// Where this profile's conversations live, when ae can say.
    account: Option<Account>,
    /// The approved `[clients]` label of a `profile@client` move, whose
    /// account [`resolve_pair`] proved is `account`; `None` is a bare move.
    pair: Option<String>,
    /// The configured facts of that command, read as a spawn reads them for
    /// its birth certificate: the analytic seat-launch record of the move.
    configured: crate::birth::Configured,
}

pub(crate) use crate::run::composed::Account;

impl Account {
    /// The account as the quota observation keys it, read from the two rows
    /// a move to it records ([`crate::quota::account_identity`]).
    fn identity(&self, tool: ToolKind) -> Option<crate::quota::RecordedIdentity> {
        let base = self.base.as_deref().map_or(
            crate::meta::RecordedConfigHomeBase::Missing,
            crate::meta::RecordedConfigHomeBase::parse,
        );
        crate::quota::account_identity(
            tool,
            &crate::meta::RecordedConfigHome::parse(&self.row),
            &base,
        )
    }
}

/// Resolve the account a profile's command would give its tool.
///
/// The lookup is CONTROLLED, not ambient — `HOME` is the launch home and every
/// other variable is unset — because this runs in the CALLER's process and the
/// caller's environment is not the pane's. It is the reading
/// `run::pair_judge::refuse_store_conflict` takes for exactly the same reason,
/// and it maps to a recorded row by `run::config_home_identity`'s rule for a
/// seat with nothing recorded yet.
///
/// `None` means ae cannot name this profile's account: a `$VAR` only the pane
/// can see, no effective `HOME`, or a path that will not canonicalize. Nothing
/// is refused on it — a move whose account ae cannot name simply cannot carry.
pub(crate) fn account_of(
    command: &crate::config::ResolvedCommand,
    tool: ToolKind,
    home: Option<&Path>,
) -> Option<Account> {
    crate::run::composed::account(command, tool, &|name| {
        if name == "HOME" {
            home.map(|path| path.display().to_string())
        } else {
            None
        }
    })
}

/// How one reseat ended, for a caller that must journal it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The seat runs its new profile, and this is what became of its
    /// conversation.
    Moved { fate: Fate },
    /// The seat runs its new profile, but its tool stopped at the
    /// account-consent dialog only the human may answer, or ae could not read
    /// the pane after the start: the move is committed and NOT successful, and
    /// nothing retries it.
    Held,
    /// Nothing of the seat changed, for the named cause, decided where it was
    /// refused. A transient one ([`CauseClass::transient`]) may pass on a retry.
    Refused(CauseClass),
    /// The move failed after the stop or in admission. A dispatcher must
    /// never advise the owner to retry a contradictory account request.
    Failed,
}

/// The class a carry refusal is journaled under: the stage that refused it
/// named the [`crate::carry::Kind`], and this only spells it.
const fn carry_class(kind: crate::carry::Kind) -> CauseClass {
    match kind {
        crate::carry::Kind::SourceMissing => CauseClass::CarrySourceMissing,
        crate::carry::Kind::TargetDiffers => CauseClass::CarryTargetDiffers,
        crate::carry::Kind::Unreadable => CauseClass::CarryUnreadable,
    }
}

/// What the stop step concluded.
enum Stop {
    /// The seat's tool was not running. NOTHING was read beyond the pane, and
    /// every refusal a dead or unreadable seat deserves belongs to
    /// [`crate::seat_relaunch::prove_dead`], which runs next — this arm is how
    /// an already-dead seat stays byte-identical to what it was before the
    /// stop existed.
    NotRunning,
    /// The tool was stopped and the pane is back at an idle shell, carrying
    /// the binary that was stopped for the record.
    Stopped(String),
    /// A refusal was printed and nothing was killed. A transient cause — a
    /// delivery in flight or a running turn — may pass on a retry.
    Refused(CauseClass),
    /// A refusal was printed: tmux would not respawn the pane, so the tool
    /// still runs.
    NotRespawned,
    /// A refusal was printed: the tool was ended, but the pane was not back at
    /// a shell after the kill.
    Failed,
}

/// Where the caller stands relative to the seat whose tool is about to be
/// ended — PURE, from the readings the stop already took.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CallerStanding {
    /// The caller's process tree does not place it under the seat's pane.
    Clear,
    /// The caller runs BENEATH that pane: ending the tool would kill it.
    Under,
    /// A reading is missing, so the two cannot be told apart — named.
    Unprovable(String),
}

/// FAIL-CLOSED BY CONSTRUCTION: every gap — no pid, no table, no row for the
/// pane or for this command, an ancestry broken before either — is
/// [`CallerStanding::Unprovable`]. `Clear` is the only answer a stop acts on.
fn caller_standing(
    pane_pid: Option<u32>,
    table: Option<&[procs::Proc]>,
    me: u32,
) -> CallerStanding {
    let (Some(pane_pid), Some(rows)) = (pane_pid, table) else {
        let gap = crate::seat_relaunch::unproven_gap(pane_pid, "", table.is_some());
        return CallerStanding::Unprovable(gap);
    };
    if !rows.iter().any(|row| row.pid == pane_pid) {
        let gap = format!("the pane's own process (pid {pane_pid}) is not in the process table");
        return CallerStanding::Unprovable(gap);
    }
    match procs::lineage(rows, pane_pid, me) {
        procs::Lineage::Under => CallerStanding::Under,
        procs::Lineage::Clear => CallerStanding::Clear,
        procs::Lineage::Broken(at) => CallerStanding::Unprovable(if at == me {
            format!("this command's own process (pid {me}) is not in the process table")
        } else {
            format!("this command's ancestry breaks at pid {at}, before the pane or pid 1")
        }),
    }
}

/// Whether a stop of the pane whose root process is `pane_pid` provably does
/// not end this command.
pub(crate) fn stands_clear(
    pane_pid: Option<u32>,
    table: Option<&[procs::Proc]>,
) -> Result<(), String> {
    match caller_standing(pane_pid, table, std::process::id()) {
        CallerStanding::Clear => Ok(()),
        CallerStanding::Under => Err("this command runs under the seat's own pane".to_owned()),
        CallerStanding::Unprovable(gap) => Err(format!(
            "ae cannot prove that this command does not run under the seat's pane ({gap})"
        )),
    }
}

/// PURE: the refusal for a pane whose tree runs a harness the seat does NOT
/// record beside the one it does — `None` when the tree holds only its own.
///
/// `respawn-pane -k` ends the pane's WHOLE tree, so a stop proven only for
/// the recorded tool would end the other one too. Asked from the SAME snapshot
/// the caller proof read, before the send-lock, the frame and the respawn, and
/// no flag lifts it: `--stop-unknown` is about an unreadable frame, and this is
/// a readable tree ae does not own whole.
fn mixed_refusal(
    rows: &[procs::Proc],
    pane_pid: u32,
    recorded: &crate::seat_relaunch::Recorded<'_>,
    target: &Target,
) -> Option<String> {
    let foreign: Vec<String> = procs::harness_rows(rows, pane_pid)
        .into_iter()
        .filter(|(_, proc, _)| !procs::name_matches(&proc.comm, recorded.binary))
        .map(|(tool, proc, place)| match place {
            procs::Lineage::Broken(at) => format!(
                "{} (pid {}, which ae cannot place: its ancestry breaks at pid {at})",
                tool.as_str(),
                proc.pid
            ),
            _ => format!("{} (pid {}, parent {})", tool.as_str(), proc.pid, proc.ppid),
        })
        .collect();
    if foreign.is_empty() {
        return None;
    }
    let profile = if recorded.profile.is_empty() {
        "no profile".to_owned()
    } else {
        format!("profile '{}'", recorded.profile)
    };
    Some(format!(
        "Error: '{}' runs its recorded {} ({profile}) in pane {}, but a harness it does not \
         record runs in, or cannot be placed outside, that pane's tree: {} — a stop ends the \
         whole tree, and ae ends only the tool a seat records, so nothing was stopped. Wait for \
         it to exit, or end it yourself, then re-run the reseat.",
        target.agent,
        recorded.binary,
        target.pane,
        foreign.join(", ")
    ))
}

/// PURE: is `probe` a pane back at an IDLE shell?
///
/// The same two questions [`crate::seat_relaunch::prove_dead`] asks, asked of
/// the readings the wait already has — a shell in the foreground and nothing
/// running under it. An unreadable pid or an unusable process table is FALSE,
/// so the wait keeps waiting and then refuses rather than declaring a pane
/// idle it could not read.
fn pane_back_at_shell(probe: &ObservedPaneProbe, table: Option<&[procs::Proc]>) -> bool {
    probe.pid.is_some()
        && crate::watchdog::command_is_shell(&probe.command)
        && table.is_some_and(|table| !procs::has_any_descendant(table, probe.pid))
}

/// How long a respawned shell must read idle, unbroken, before the dead proof.
const STOP_SETTLE: Duration = Duration::from_secs(1);

/// The index of the reading that completes [`STOP_SETTLE`] of unbroken quiet
/// since the respawn, or `None`: a fresh shell reads idle before its startup
/// hooks spawn, so any unclean reading, a failed probe included, restarts it.
/// Named residual: a child later than the window still races the dead proof.
fn settled(readings: impl IntoIterator<Item = (Duration, bool)>) -> Option<usize> {
    let mut since = None;
    for (at, (elapsed, back)) in readings.into_iter().enumerate() {
        if !back {
            since = None;
            continue;
        }
        let first = *since.get_or_insert(elapsed);
        if elapsed.saturating_sub(first) >= STOP_SETTLE {
            return Some(at);
        }
    }
    None
}

/// The post-stop wait: at most [`STOP_POLLS`] of `tick` (pause, then time since
/// the respawn) and `read` (probe and table, `None` if it failed), [`settled`].
fn wait_back_at_shell(
    mut tick: impl FnMut() -> Duration,
    mut read: impl FnMut() -> Option<(ObservedPaneProbe, Option<Vec<procs::Proc>>)>,
) -> bool {
    settled((0..STOP_POLLS).map(|_| {
        let at = tick();
        let back =
            read().is_some_and(|(probe, table)| pane_back_at_shell(&probe, table.as_deref()));
        (at, back)
    }))
    .is_some()
}

/// What a timed-out stop SAYS, from the last reading it could take.
///
/// The two cases need different advice and conflating them wastes a human's
/// time. A SHELL in the foreground means the respawn took and something runs
/// under it, which usually finishes — re-running the reseat is the right next
/// step. A NON-shell foreground means the pane came back running something
/// else, which for an ae seat pane cannot happen and for a pane made by hand
/// means the respawn restarted that pane's own start command: no number of
/// retries changes it, so the advice is to look rather than try again.
fn stop_timeout_advice(probe: Option<&ObservedPaneProbe>) -> (String, &'static str) {
    let Some(probe) = probe else {
        return (
            "the pane stopped answering".to_owned(),
            "look at the pane before trying again.",
        );
    };
    if crate::watchdog::command_is_shell(&probe.command) {
        return (
            "its shell is back but something still runs under it".to_owned(),
            "re-run the reseat once that finishes.",
        );
    }
    (
        format!("'{}' holds its foreground", probe.command),
        "look at the pane: the respawn did not leave a shell, so re-running will not help.",
    )
}

/// Whether one capture PROVES the seat sits on its vendor's usage limit over an
/// empty input box.
///
/// The limit is the vendor's own row, read by the watchdog's one reader. The
/// EMPTY box is the frame grammar's own recognition: it reads a frame only
/// when the prompt row holds nothing, so a draft reads no frame at all. A
/// tool with neither grammar proves nothing.
///
/// The row must be CURRENT: an unknown verdict proves the limit only when the
/// nearest row above the box is that cell, never a limit left in the transcript,
/// or claude 2.1.296's own row for a limit wait the human cancelled (measured),
/// or when nothing but blank rows, user-echo blocks and the vendor's own limit
/// rows follow the cell down to the box (`watchdog::limit_standing`): a message
/// delivered to a limited seat, or the vendor's head drawn under its cell
/// (claude 2.1.317), is not a turn.
///
/// A tool that draws its limit as a MENU in place of the box has no box to
/// read: the menu as the capture's live bottom, with no turn drawn above it
/// (`watchdog::limit_menu_idle`), is the proof, and nothing is answered in it.
/// Once that menu is answered, Claude Code 2.1.353 draws the limit only in the
/// live footer under its empty box (`watchdog::limit_footer_idle`), and that
/// footer with no running turn is the proof.
///
/// Muse's frame is no frame of the grammar above (it classifies unknown), so its
/// stop is proven by `watchdog::limit_standing` alone: the usage-limit block as
/// the newest transcript block over an empty box, and no background task below.
/// Agy's input is unmodelled (`read_frame` reads none), so its limit stop is proven
/// the same way and ONLY the limit's: the `⚠` row, its `Error ID:` row and
/// exactly the measured empty composer, nothing else (`watchdog::agy_limit_standing`).
fn limit_proven(capture: &str, agent_bin: &str, tool: ToolKind) -> bool {
    if crate::watchdog::limit_menu_idle(capture, agent_bin)
        || crate::watchdog::limit_footer_idle(capture, agent_bin)
    {
        return true;
    }
    // Muse draws a frame claude's grammar does not read (`classify` says unknown
    // for every muse frame, idle ones included, and stays so): its limit stop is
    // proven by its own scan alone, which reads the block, the empty box and the
    // footer below it, and refuses a background task.
    if tool.limit_screen_scanned() {
        return crate::watchdog::limit_standing(capture, agent_bin)
            == crate::watchdog::LimitStanding::Stands;
    }
    let (Some(rows), Some(frame)) = (
        crate::watchdog::limit_rows(capture, agent_bin),
        crate::harness_state::read_frame(capture, tool),
    ) else {
        return false;
    };
    frame.state != HarnessState::Unknown
        || frame.current.is_some_and(|current| {
            tool.limit_wait_cancelled(&current)
                || rows
                    .iter()
                    .any(|row| row.trim().replace('\u{a0}', " ") == current)
        })
        || crate::watchdog::limit_standing(capture, agent_bin)
            == crate::watchdog::LimitStanding::Stands
}

/// One frame reading: its state, whether it proves the usage limit, and the
/// capture it was read from (`None` when ae could not take one).
type Reading<'a> = (HarnessState, bool, Option<&'a str>);

/// The reason a refused stop names first, so the head a journal keeps carries
/// it: the first reading that proves nothing decides; two readings that each
/// prove but not alike (a frame that changed between them) say so.
fn refusal_why(first: Reading<'_>, second: Reading<'_>, agent_bin: &str, tool: ToolKind) -> String {
    frame_gap(first, agent_bin, tool)
        .or_else(|| frame_gap(second, agent_bin, tool))
        .unwrap_or_else(|| "the frame changed between the two readings".to_owned())
}

/// Why one reading did not prove the frame, as the refusal names it first — a
/// journal record keeps only the line's head — or `None` when the reading
/// proves the stop on its own (idle, or the limit proven).
fn frame_gap(reading: Reading<'_>, agent_bin: &str, tool: ToolKind) -> Option<String> {
    let (state, limited, capture) = reading;
    if state == HarnessState::Idle || limited {
        return None;
    }
    // Muse's frame is read by its own scan, never by the claude grammar the
    // classifier routes it to, so a muse capture is always a frame to judge; so
    // is an agy capture, which no grammar reads.
    let Some(capture) = capture.filter(|capture| {
        tool.limit_screen_scanned() || crate::harness_state::read_frame(capture, tool).is_some()
    }) else {
        return Some("no frame".to_owned());
    };
    Some(match crate::watchdog::limit_standing(capture, agent_bin) {
        crate::watchdog::LimitStanding::RowAfterCell(row) => {
            format!("row after the limit row: \"{}\"", row.replace('"', ""))
        }
        crate::watchdog::LimitStanding::BackgroundTask(row) => {
            format!("background task: \"{}\"", row.replace('"', ""))
        }
        // A tool whose input no grammar reads and whose scan finds no limit
        // cell has no frame at all, as it had before the scan: agy's refusal
        // for a seat that is not on its limit keeps saying so.
        crate::watchdog::LimitStanding::NoCell if !tool.input_model().is_modelled() => {
            "no frame".to_owned()
        }
        crate::watchdog::LimitStanding::NoBox if tool.limit_screen_scanned() => {
            "no empty box under the limit row".to_owned()
        }
        crate::watchdog::LimitStanding::Stands if tool.limit_screen_scanned() => return None,
        _ => "no limit row".to_owned(),
    })
}

/// Why two readings did not prove the vendor limit, for a stop only the
/// limit may prove ([`StopPolicy::Limit`]): an idle box proves nothing here,
/// so each reading is judged as if it were unknown.
fn limit_why(first: Reading<'_>, second: Reading<'_>, agent_bin: &str, tool: ToolKind) -> String {
    refusal_why(as_unknown(first), as_unknown(second), agent_bin, tool)
}

/// One reading with its state set aside: what is left of it once an idle box
/// counts as no proof.
const fn as_unknown(reading: Reading<'_>) -> Reading<'_> {
    let (_, limited, capture) = reading;
    (HarnessState::Unknown, limited, capture)
}

/// PURE: the refusal of a stop only the vendor limit may prove, its reason
/// first so the head a journal keeps names it. The caller adds the owner's
/// command ([`run_as_orchestrator`]).
fn limit_refusal(why: &str, target: &Target) -> String {
    format!(
        "Error: limit not proven ({why}) — the orchestrator seat moves a seat of another \
         session only when the vendor's usage-limit line over an empty box is proven on two \
         readings, and '{}' in pane {} shows none. Nothing was stopped or reseated.",
        target.agent, target.pane
    )
}

/// The stop's answer for a seat whose tool is not running: nothing to stop,
/// except under [`StopPolicy::Limit`], where a tool that is not running shows
/// no limit to prove and the move is refused.
fn not_running(policy: StopPolicy, target: &Target, err: &mut impl Write) -> io::Result<Stop> {
    if policy != StopPolicy::Limit {
        return Ok(Stop::NotRunning);
    }
    writeln!(err, "{}", limit_refusal("no running tool", target))?;
    Ok(Stop::Refused(CauseClass::UnknownFrame))
}

/// Whether the reading that decides a refusal — the first that proves nothing,
/// as [`refusal_why`] reads them — shows nothing but the stop and the seat's
/// background tasks: the one frame a refusal names `background-task` (#304).
fn background_only(first: Reading<'_>, second: Reading<'_>, tool: ToolKind) -> bool {
    tool.background_tasks_read()
        && [first, second]
            .into_iter()
            .find(|(state, limited, _)| *state != HarnessState::Idle && !limited)
            .and_then(|(_, _, capture)| capture)
            .and_then(crate::watchdog::muse_background_tasks)
            .is_some()
}

/// The last word on a stop that ends a seat's background tasks (#304), from
/// the two readings that proved it and a third taken under every lock, the
/// clock `now`, and the server's clients (`None` when they could not be read)
/// with the pane they are judged for: the titles the stop ends, or why it may
/// not.
fn long_limit_last_word(
    captures: [Option<&str>; 3],
    ask: LongLimit,
    now: i64,
    (clients, pane): (Option<&[crate::tmux::ObservedClient]>, &str),
) -> Result<Vec<String>, &'static str> {
    let Some(clients) = clients else {
        return Err("ae cannot read the pane's clients");
    };
    // `viewing_input` skips a client whose input it cannot read; here that
    // client may have just typed, so it refuses.
    if clients
        .iter()
        .any(|client| client.pane == pane && client.activity.is_none())
    {
        return Err("ae cannot read the input of a client viewing the pane");
    }
    let input = crate::watchdog_daemon::viewing_input(Some(clients), pane);
    if input.is_some_and(|at| i64::try_from(at).unwrap_or(i64::MAX) >= ask.opened) {
        return Err("a client gave the pane input since the move began");
    }
    let [Some(first), Some(second), Some(third)] = captures else {
        return Err("ae could not read the frame again");
    };
    crate::autoreseat::long_limit_stop(&[first, second, third], ask.key, now)
        .map(|proof| proof.tasks)
        .map_err(LongLimitGap::words)
}

/// The seat's current harness frame, fail-closed, whether that SAME capture
/// proves the seat sits on its usage limit, the capture itself, and whether
/// tmux printed it as valid UTF-8 (only a strict capture compares as bytes).
///
/// A capture ae could not take is [`HarnessState::Unknown`], never idle: the
/// absence of a reading is not evidence that a turn is not running.
fn frame(
    target: &Target,
    tool: ToolKind,
    agent_bin: &str,
    (dir, session): (&Path, &str),
) -> (HarnessState, bool, Option<String>, bool) {
    // ONE sample: the capture and the release proof for those bytes, each of
    // the two readings on its own (`autotrust::seat_sample`).
    let seat = crate::autotrust::SampleSeat {
        server: &target.server,
        pane: &target.pane,
        dir,
        session,
        slot: &target.slot,
        tool,
    };
    crate::autotrust::seat_sample(&seat, || {
        transport::capture_pane_checked(&target.server, &target.pane)
    })
    .map_or(
        (HarnessState::Unknown, false, None, false),
        |((capture, strict), release)| {
            (
                crate::harness_state::classify_seat(&capture, tool, &release),
                limit_proven(&capture, agent_bin, tool),
                Some(capture),
                strict,
            )
        },
    )
}

/// Whether the seat's box holds a draft, by the styled screen the delivery
/// gate reads: a dialog reads as no box and a hint as an empty one. The words
/// themselves are never read out.
fn holds_draft(target: &Target, tool: ToolKind) -> bool {
    transport::capture_screen(&target.server, &target.pane, crate::tmux::Styling::Escapes)
        .is_some_and(|frame| {
            crate::deliver::box_occupancy(&frame, tool)
                == crate::deliver::region::Occupancy::Occupied
        })
}

/// A turn can run even when the ordinary frame reader sees no empty box.
/// A Codex draft already requires --stop-unknown. With the flag, a hung
/// seat can still move if both captures prove the same bytes. The separate
/// witness for a counted Busy frame still applies below.
fn turn_behind_input(tool: ToolKind, policy: StopPolicy, reads: [Option<(&str, bool)>; 2]) -> bool {
    if tool.refresh_reads() == RefreshReads::StatusLine
        && (policy != StopPolicy::Unknown
            || matches!(reads, [Some((a, true)), Some((b, true))] if a == b))
    {
        return false;
    }
    reads
        .into_iter()
        .flatten()
        .any(|(capture, _)| crate::harness_state::turn_with_input(capture, tool))
}

/// The background work a stop would kill, as the first of the two readings that
/// marks any names it: work that starts between them refuses too.
fn background_stop(first: Option<&str>, second: Option<&str>, tool: ToolKind) -> Option<String> {
    [first, second]
        .into_iter()
        .flatten()
        .find_map(|capture| crate::harness_state::background_work(capture, tool))
}

/// The oldest `@ae_frozen` witness a manual `--stop-unknown` accepts, in
/// seconds from the capture it was judged on: three default watchdog cycles.
/// The watchdog rewrites the witness every cycle while the frame stays
/// decayed, so a live watchdog keeps it far younger; one older than this
/// refuses, the conservative side (a missed cycle, a stopped watchdog, or a
/// configured cadence above it).
const FROZEN_WITNESS_MAX_AGE_SECS: i64 = 180;

/// The seat a frozen witness must name, as reseat proved it under its locks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrozenSeat<'a> {
    /// The target pane.
    pub(crate) pane: &'a str,
    /// The live tool start (`autotrust::start_of`), `None` when unproven.
    pub(crate) start: Option<&'a str>,
    /// Epoch seconds now.
    pub(crate) now: i64,
}

/// Why a frozen witness does not let a Busy seat stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrozenGap {
    /// No witness in the grammar, or none at all.
    NoWitness,
    /// A reading failed or is not Busy on codex's counted status row.
    NotCounted,
    /// A capture was not valid UTF-8, so its bytes cannot be compared.
    NotStrict,
    /// The two captures differ: the screen moved between them.
    Moved,
    /// The captures are not the frame the witness was judged on.
    OtherFrame,
    /// The witness names another pane.
    OtherPane,
    /// Reseat could not prove the tool start.
    NoStart,
    /// The witness names another tool start.
    OtherStart,
    /// The witness is older than [`FROZEN_WITNESS_MAX_AGE_SECS`].
    Stale,
    /// The witness claims a capture later than now.
    Future,
}

/// Whether a codex seat whose two readings both read Busy may stop as an
/// Unknown seat under a manual `--stop-unknown`: the watchdog's `@ae_frozen`
/// witness (`witness`, raw) must name this pane and this live tool start,
/// fresh, and both captures (`reads`: text and strict UTF-8, `None` when the
/// capture failed) must be Busy on codex's counted status row, byte-identical
/// to each other and the frame the witness was judged on.
///
/// The witness is a claim anyone on the tmux server can forge. A forged one
/// can only turn a Busy refusal into the stop a caller opted into with the
/// flag, and only on a screen that did not visibly move between the two
/// captures, at least [`FRAME_GAP`] apart, while codex counts a live turn in
/// whole seconds on that row. It proves no hang: a genuinely busy turn whose
/// screen stays static can still stop.
pub(crate) fn frozen_stop(
    witness: &str,
    seat: FrozenSeat<'_>,
    reads: [Option<(&str, bool)>; 2],
    tool: ToolKind,
) -> Result<(), FrozenGap> {
    let claim = crate::harness_state::decode_frozen(witness).ok_or(FrozenGap::NoWitness)?;
    let [Some((first, first_strict)), Some((second, second_strict))] = reads else {
        return Err(FrozenGap::NotCounted);
    };
    if !crate::harness_state::counted_busy(first, tool)
        || !crate::harness_state::counted_busy(second, tool)
    {
        return Err(FrozenGap::NotCounted);
    }
    if !(first_strict && second_strict) {
        return Err(FrozenGap::NotStrict);
    }
    if first.as_bytes() != second.as_bytes() {
        return Err(FrozenGap::Moved);
    }
    if crate::watchdog::capture_digest(first) != claim.digest {
        return Err(FrozenGap::OtherFrame);
    }
    if claim.pane != seat.pane {
        return Err(FrozenGap::OtherPane);
    }
    let start = seat.start.ok_or(FrozenGap::NoStart)?;
    if claim.start != start {
        return Err(FrozenGap::OtherStart);
    }
    let age = seat.now.saturating_sub(claim.observed);
    if age < 0 {
        return Err(FrozenGap::Future);
    }
    if age > FROZEN_WITNESS_MAX_AGE_SECS {
        return Err(FrozenGap::Stale);
    }
    Ok(())
}

/// Whether the tool start proved after the second capture is the one proved
/// before the first: both proven and equal. An unproven start on either side
/// holds nothing, so a tool replaced between them never spends a witness.
fn start_held(before: Option<&str>, after: Option<&str>) -> bool {
    before.is_some() && after == before
}

/// The live tool start under `pid`, spelled as `autotrust::start_of` spells
/// it, for the incarnation the locked meta (`bytes`) proves: `None` when the
/// pid or the table is missing, the launch row is legacy, duplicated or
/// damaged (`tracked::launch_row`, the watchdog's own reader), or the table
/// names no one tool start.
fn live_start(
    pid: Option<u32>,
    table: Option<&[procs::Proc]>,
    target: &Target,
    bytes: &[u8],
    agent_bin: &str,
) -> Option<String> {
    let tracked::LaunchRow::Token(launch) = tracked::launch_row(bytes, &target.slot) else {
        return None;
    };
    crate::autotrust::start_of(table?, pid?, (&target.slot, launch), agent_bin)
}

/// Whether a stop refused at the limit leaves the typed unknown-frame row:
/// only the orchestrator's dispatched move of a seat of another session, and
/// only when both readings of the running tool read unknown with a capture.
fn unknown_frame_due(route: Route, first: Reading<'_>, second: Reading<'_>) -> bool {
    let unknown =
        |(frame, _, capture): Reading<'_>| frame == HarnessState::Unknown && capture.is_some();
    route == Route::Dispatched && unknown(first) && unknown(second)
}

/// Record a dispatched move refused because both readings of the running
/// tool's frame read unknown, in the target session's own journal with the
/// complete target route: `ref` the judged start, the summary its process
/// start time and the hash of one checked screen (`-` when that capture fails
/// or is not valid UTF-8), never the screen's words. A start that cannot be
/// proved, or a session with no usable id, writes nothing: the refusal stands
/// either way.
fn record_unknown_frame(
    dir: &Path,
    target: &Target,
    start: Option<&str>,
    err: &mut impl Write,
) -> io::Result<()> {
    let Some(start) = start else {
        return Ok(());
    };
    let Some(start_at) = start
        .rsplit_once(':')
        .and_then(|(_, pid)| pid.parse::<u32>().ok())
        .and_then(crate::deliver::receipt::identity_of)
    else {
        return Ok(());
    };
    let frame = transport::capture_screen_checked(&target.server, &target.pane)
        .filter(|(_, valid)| *valid)
        .map(|(screen, _)| crate::dialog::frame_hash(&screen));
    let session = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let session_id = crate::meta::session_id_in(dir);
    let Some(id) = crate::events::SessionKey::new(session, &session_id).id else {
        writeln!(
            err,
            "ae: reseat: the unknown-frame refusal was not recorded: the session has no usable id"
        )?;
        return Ok(());
    };
    let summary = crate::dialog::dispatched_summary(&start_at, frame.as_deref());
    let line = tracked::event_line(&EventFields {
        ts: Timestamp::now(),
        actor: crate::dialog::DISPATCH_ACTOR,
        action: crate::dialog::DISPATCHED_ACTION,
        target: &target.agent,
        reference: start,
        actor_slot: "",
        actor_session: "",
        target_slot: &target.slot,
        target_session: session,
        actor_session_id: "",
        target_session_id: id,
        target_server: "",
        target_pane: &target.pane,
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: &summary,
        body_file: "",
    });
    if let Err(why) = crate::store::open(dir).append_event(&line) {
        writeln!(
            err,
            "ae: reseat: the unknown-frame refusal was not recorded: {why}"
        )?;
    }
    Ok(())
}

/// The one line a Busy refusal adds for a hand at the command line, without
/// the flag, when the watchdog's fresh witness names exactly this frame, pane
/// and tool start: the same move as typed, with the flag.
fn frozen_hint(parsed: &Parsed, target: &Target) -> String {
    format!(
        "The watchdog judged its screen frozen: if no turn really runs in pane {}, \
         `{} --stop-unknown` stops it. That witness proves no hang, and a running turn whose \
         screen stays still would stop too.",
        target.pane,
        owner_command(parsed)
    )
}

/// Whether two readings of a seat's frame, neither of them `Busy`, let a stop
/// act under `policy`. An idle box on BOTH is one proof. A seat on its usage
/// limit draws the vendor's row where a finished turn would sit, so its frame
/// never reads idle: that row over an EMPTY box on BOTH is the other. One
/// reading is never enough, because a seat handed work between the two reads
/// differently the second time. `--stop-unknown` lifts the rest.
fn may_stop(
    (first, first_limited): (HarnessState, bool),
    (second, second_limited): (HarnessState, bool),
    policy: StopPolicy,
) -> bool {
    let proven_idle =
        policy != StopPolicy::Limit && first == HarnessState::Idle && second == HarnessState::Idle;
    let proven_limited = limit_stops(first_limited, second_limited, policy);
    proven_idle || proven_limited || policy == StopPolicy::Unknown
}

/// Whether the vendor's usage limit, proven on both readings, lets `policy` stop.
fn limit_stops(first: bool, second: bool, policy: StopPolicy) -> bool {
    policy != StopPolicy::Idle && first && second
}

/// STOP THE SEAT'S TOOL, in place. Runs UNDER the lifecycle lock, BEFORE the
/// dead proof and before anything durable is written.
///
/// The mechanism is `respawn-pane -k`, the same tmux verb ae already uses to
/// replace a monitor process: measured on tmux 3.7b it keeps the pane id, the
/// pane's `@ae_*` options, its index and its scrollback, kills the pane's
/// process tree, and leaves tmux's default shell in the directory `-c` names.
/// No new process door, and no signal ae would need `unsafe` to send.
#[allow(
    clippy::too_many_lines,
    reason = "the stop ladder, kept in one place beside the order it enforces"
)]
fn stop_running_tool(
    dir: &Path,
    target: &Target,
    bytes: &[u8],
    parsed: &Parsed,
    hook: &mut dyn FnMut() -> bool,
    err: &mut impl Write,
    progress: Option<&mut SeatWait<'_>>,
) -> io::Result<Stop> {
    let policy = parsed.stop;
    let agent_bin = crate::deliver::recorded_binary(dir, &target.slot);
    // IS IT RUNNING? Read the way the dead proof reads it, from ONE probe and
    // ONE process-table snapshot. A seat with no recorded tool, or a pane that
    // will not answer, is not something this step may kill: the dead proof
    // names both, in its own words, a moment from now.
    let mut absent = || {
        if parsed.route == Route::Peer {
            writeln!(err, "{NO_STANDING_LIMIT}")?;
            return Ok(Stop::Refused(CauseClass::UnknownFrame));
        }
        not_running(policy, target, err)
    };
    let Some(probe) = transport::observe_pane_probe(&target.server, &target.pane) else {
        return absent();
    };
    let table = procs::snapshot();
    let walk = probe.pid.map_or(Descendancy::Unknown, |pid| {
        procs::descendancy(table.as_deref(), pid, &agent_bin)
    });
    if !crate::seat_relaunch::identity_proven(&probe.command, &agent_bin, walk) {
        return absent();
    }

    // FROM HERE THE TOOL IS RUNNING, and every arm below refuses before the
    // first write. The working copy first, because it is a DURABLE fact the
    // records already carry and the shell is respawned into it: refusing on it
    // after the kill would be the worst order this verb could take.
    let work_dir = match crate::seat_relaunch::seat_work_dir(bytes, &target.slot) {
        Ok(work_dir) => work_dir,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(Stop::Refused(CauseClass::Other));
        }
    };
    // NOT FROM UNDER THE SEAT ITSELF. The pane check upstream catches a caller
    // ae stamped; this catches the other half — a process the target's own
    // tool started, which carries no `$TMUX_PANE` of its own to compare. Both
    // halves need the pid and the table, so a gap in either REFUSES: ae will
    // not kill a tool it cannot prove is not its own parent.
    match caller_standing(probe.pid, table.as_deref(), std::process::id()) {
        CallerStanding::Clear => {
            // Clear PROVES the pid and the table, so the tree is read from the
            // very snapshot the caller proof just used.
            if let (Some(pid), Some(rows)) = (probe.pid, table.as_deref()) {
                let recorded = crate::seat_relaunch::Recorded {
                    binary: &agent_bin,
                    profile: &crate::lifecycle::meta_value(
                        bytes,
                        &format!("profile.{}", target.slot),
                    ),
                };
                if let Some(line) = mixed_refusal(rows, pid, &recorded, target) {
                    writeln!(err, "{line}")?;
                    return Ok(Stop::Refused(CauseClass::Other));
                }
            }
        }
        CallerStanding::Under => {
            writeln!(
                err,
                "Error: this command runs UNDER '{}' (pane {}) — stopping that tool would kill \
                 the process asking for the reseat. Run it from another seat, or from a plain \
                 shell.",
                target.agent, target.pane
            )?;
            return Ok(Stop::Refused(CauseClass::Other));
        }
        CallerStanding::Unprovable(gap) => {
            writeln!(
                err,
                "Error: '{}' is running in pane {} and ae cannot prove this command is not \
                 running under it ({gap}) — nothing was stopped.",
                target.agent, target.pane
            )?;
            return Ok(Stop::Refused(CauseClass::Other));
        }
    }
    // THE PANE'S SEND-LOCK, so no delivery can land a turn between the frame
    // ae reads and the kill it decides from. Held across the reading, the
    // respawn and the wait, and dropped with this scope — the seed turn later
    // takes no such lock and cannot deadlock against it.
    let Some(_send_lock) = crate::deliver::lock_target(dir, &target.pane, SEND_LOCK_WAIT) else {
        writeln!(
            err,
            "Error: a delivery holds pane {} of '{}' — nothing was stopped. Try again once it \
             finishes.",
            target.pane, target.agent
        )?;
        return Ok(Stop::Refused(CauseClass::Lock));
    };
    // Read the journal again under the send-lock. A delivery could have
    // appended a record since the gate, including a torn one.
    if parsed.route.orchestrator_guarded()
        && crate::meta::meta_agent_role(bytes) == crate::meta::MetaAgentRole::Role
        && let Some(what) = parsed
            .route
            .journal_hold(dir, (&parsed.session, &target.slot, &target.agent))
    {
        writeln!(err, "Error: {what} — nothing was stopped.")?;
        return Ok(Stop::Refused(CauseClass::Busy));
    }
    // THE FRAME. Only a POSITIVELY proven idle box may be stopped, and it is
    // proven TWICE: `Busy` short-circuits on the first reading, and a seat
    // that was handed work between the two readings is caught by the second.
    let tool = ToolKind::from_binary_name(&agent_bin);
    let busy = |err: &mut dyn Write| -> io::Result<()> {
        writeln!(
            err,
            "Error: '{}' is BUSY — a turn is running in pane {}. Wait for it, or \
             `{}/interrupt {}` first, then re-run the reseat.",
            target.agent,
            target.pane,
            dir.display(),
            target.agent
        )
    };
    let (first, first_limited, first_capture, first_strict) =
        frame(target, tool, &agent_bin, (dir, &parsed.session));
    // THE FROZEN WITNESS is asked of nothing but a strict capture that reads
    // Busy on codex's counted status row: every other Busy refuses on the
    // first reading, with or without the flag, as it always has.
    let counted = first.is_busy()
        && first_strict
        && first_capture
            .as_deref()
            .is_some_and(|capture| crate::harness_state::counted_busy(capture, tool));
    if first.is_busy() && !(policy == StopPolicy::Unknown && counted) {
        busy(err)?;
        // The way out, named once and only for a hand at the command line: a
        // fresh witness for exactly this frame, pane and tool start. The
        // refusal stays a refusal, and no automatic route asks.
        if counted && policy == StopPolicy::Proven && parsed.ended.borrow().cli {
            let read = first_capture.as_deref().map(|capture| (capture, true));
            let start = live_start(probe.pid, table.as_deref(), target, bytes, &agent_bin);
            let witness =
                transport::observe_pane_frozen(&target.server, &target.pane).unwrap_or_default();
            let seat = FrozenSeat {
                pane: &target.pane,
                start: start.as_deref(),
                now: Timestamp::now().epoch(),
            };
            if frozen_stop(&witness, seat, [read, read], tool).is_ok() {
                writeln!(err, "{}", frozen_hint(parsed, target))?;
            }
        }
        return Ok(Stop::Refused(CauseClass::Busy));
    }
    std::thread::sleep(FRAME_GAP);
    let (second, second_limited, second_capture, second_strict) =
        frame(target, tool, &agent_bin, (dir, &parsed.session));
    let reads = [
        first_capture
            .as_deref()
            .map(|capture| (capture, first_strict)),
        second_capture
            .as_deref()
            .map(|capture| (capture, second_strict)),
    ];
    if turn_behind_input(tool, policy, reads) {
        busy(err)?;
        return Ok(Stop::Refused(CauseClass::Busy));
    }
    // The usual limit proof can accept a line left by a completed turn.
    // A peer also needs the limit to stand on each of these same two reads.
    if parsed.route == Route::Peer {
        let stands = |capture: &str| {
            crate::harness_state::standing_limit(capture, &agent_bin)
                && !crate::harness_state::running_turn(capture, &agent_bin)
                && !crate::harness_state::has_human_draft(capture, tool)
                && crate::watchdog::human_prompt_class(capture, &agent_bin).is_none()
        };
        if !(first_limited
            && second_limited
            && first_strict
            && second_strict
            && first_capture.as_deref().is_some_and(stands)
            && second_capture.as_deref().is_some_and(stands))
        {
            writeln!(err, "{NO_STANDING_LIMIT}")?;
            return Ok(Stop::Refused(CauseClass::UnknownFrame));
        }
    }
    if first.is_busy() || second.is_busy() {
        // `--stop-unknown` alone reaches here with a Busy reading: it stops
        // only on the watchdog's frozen witness, and only when the tool start
        // proved after the second capture is the one proved before the first
        // from the caller proof's own snapshot — a tool replaced without ae's
        // locks never spends an old witness. The clock is read after that
        // last proof, so a slow one cannot spend a witness that went stale.
        let witnessed = first.is_busy() && second.is_busy() && {
            let start = live_start(probe.pid, table.as_deref(), target, bytes, &agent_bin);
            let witness =
                transport::observe_pane_frozen(&target.server, &target.pane).unwrap_or_default();
            let again = transport::observe_pane_probe(&target.server, &target.pane)
                .and_then(|probe| probe.pid);
            let fresh = procs::snapshot();
            let after = live_start(again, fresh.as_deref(), target, bytes, &agent_bin);
            let same = start_held(start.as_deref(), after.as_deref());
            let seat = FrozenSeat {
                pane: &target.pane,
                start: start.as_deref(),
                now: Timestamp::now().epoch(),
            };
            same && frozen_stop(&witness, seat, reads, tool).is_ok()
        };
        if !witnessed {
            busy(err)?;
            return Ok(Stop::Refused(CauseClass::Busy));
        }
    }
    // BACKGROUND WORK the tool itself marks dies with it, whatever else the
    // frame proves. Only a proven limit and `--stop-unknown` stop it; a stop
    // only the limit may prove refuses below in its own words.
    if !matches!(policy, StopPolicy::Unknown | StopPolicy::Limit)
        && !limit_stops(first_limited, second_limited, policy)
        && let Some(work) =
            background_stop(first_capture.as_deref(), second_capture.as_deref(), tool)
    {
        // Effort and refresh restart in place. Replaying their synthetic
        // profile as a manual reseat would ask for the profile already in use.
        let advice = if parsed.route == Route::Manual && !parsed.ended.borrow().cli {
            " before the restart".to_owned()
        } else {
            format!(
                ", or, to kill it with the tool, run: {} --stop-unknown",
                owner_command(parsed)
            )
        };
        writeln!(
            err,
            "Error: background work still runs ({work}) — end the background work{advice} — \
             '{}' runs it in pane {}. Nothing was stopped or reseated.",
            agent_bin, target.pane
        )?;
        return Ok(Stop::Refused(CauseClass::BackgroundTask));
    }
    let quiet = policy == StopPolicy::QuietStart
        && crate::autoreseat::quiet_pair(
            first_capture.as_deref(),
            second_capture.as_deref(),
            &agent_bin,
        );
    let proven = quiet || may_stop((first, first_limited), (second, second_limited), policy);
    // A limit episode's move may end the seat's background tasks when both
    // readings show nothing else and the vendor's own row proves the limit
    // long (#304); every other unproven frame refuses as it always has.
    let long = parsed
        .long_limit
        .filter(|_| !proven && tool.background_tasks_read())
        .map(
            |ask| match (first_capture.as_deref(), second_capture.as_deref()) {
                (Some(first), Some(second)) => crate::autoreseat::long_limit_stop(
                    &[first, second],
                    ask.key,
                    Timestamp::now().epoch(),
                ),
                _ => Err(LongLimitGap::NotBackgroundOnly),
            },
        );
    if !proven && !matches!(long, Some(Ok(_))) {
        // The next step FIRST, with its precondition: a record keeps only the
        // line's head, and `--stop-unknown` is safe only on what a human sees.
        let limited = transport::capture_pane(&target.server, &target.pane)
            .is_some_and(|capture| crate::watchdog::limit_notice(&capture, &agent_bin).is_some());
        let first = (first, first_limited, first_capture.as_deref());
        let second = (second, second_limited, second_capture.as_deref());
        // The orchestrator's move proves the limit or nothing: an idle box is
        // no proof for it, and no flag it may pass lifts the refusal.
        if policy == StopPolicy::Limit {
            let why = limit_why(first, second, &agent_bin, tool);
            writeln!(err, "{}", limit_refusal(&why, target))?;
            // Both readings of the running tool read unknown: the typed row
            // the dialog-stuck pass reads, for the start this stop judged.
            if unknown_frame_due(parsed.route, first, second) {
                let start = live_start(probe.pid, table.as_deref(), target, bytes, &agent_bin);
                record_unknown_frame(dir, target, start.as_deref(), err)?;
            }
            return Ok(Stop::Refused(CauseClass::UnknownFrame));
        }
        // WHY first, so the head a journal keeps names it: the first reading
        // that proves nothing decides; two readings that each prove but not
        // alike (a frame that changed between them) say so.
        let why = refusal_why(first, second, &agent_bin, tool);
        if background_only(first, second, tool) {
            let gap = long
                .and_then(Result::err)
                .map_or_else(String::new, |gap| format!("; {}", gap.words()));
            writeln!(
                err,
                "Error: frame not proven ({why}{gap}) — once its box is empty and its background \
                 task may end, run: {} --stop-unknown — a stop would end the task '{}' runs in \
                 pane {}. Nothing was reseated.",
                owner_command(parsed),
                agent_bin,
                target.pane
            )?;
            return Ok(Stop::Refused(CauseClass::BackgroundTask));
        }
        // A stop would lose what the box holds, so a person is offered no
        // flag. The watchdog's own move records its command as it was.
        if parsed.route == Route::Manual && holds_draft(target, tool) {
            writeln!(
                err,
                "Error: frame not proven (unsent text in the input box) — send or clear the text \
                 of '{}' in pane {}, then run: {}. Nothing was reseated.",
                target.agent,
                target.pane,
                owner_command(parsed)
            )?;
            return Ok(Stop::Refused(CauseClass::UnknownFrame));
        }
        writeln!(
            err,
            "Error: frame not proven ({why}) — once its box is empty and {}, run: {} \
             --stop-unknown — ae cannot read '{}'s frame in pane {}, so it cannot tell a running \
             turn from an idle box. Nothing was reseated.",
            if limited {
                "the limit line is its newest row"
            } else {
                "no turn runs"
            },
            owner_command(parsed),
            agent_bin,
            target.pane
        )?;
        return Ok(Stop::Refused(CauseClass::UnknownFrame));
    }

    // Asked before the caller spends its last word: a copy recorded since
    // `bytes` were read makes what the caller prepared name the one before it.
    let works = crate::forkid::settle_pane(dir, &target.server, &target.pane, &target.slot);
    let key = format!("harness_session.{}", target.slot);
    let now = crate::meta::read_bytes(dir).unwrap_or_default();
    let now = crate::lifecycle::meta_value(&now, &key);
    let who = &target.agent;
    let late = match &works {
        Verdict::Unsettled(id) => Some(format!(
            "{id}, and ae could not prove or record it as a copy of the one it holds; look at {}",
            crate::run::must_resume_marker(dir, &target.slot).display()
        )),
        _ if now != crate::lifecycle::meta_value(bytes, &key)
            && crate::forkid::copy_recorded(dir, &target.slot) =>
        {
            Some(format!(
                "{now}, a copy of the one it recorded, and ae has recorded it now"
            ))
        }
        _ => None,
    };
    if let Some(late) = late {
        let next = "So nothing was stopped: run the command again in a few seconds.";
        writeln!(err, "Error: '{who}' works in conversation {late}. {next}")?;
        return Ok(Stop::Refused(CauseClass::Other));
    }
    // A refresh can wait: it ends no Claude whose conversation ae did not prove.
    if policy == StopPolicy::Idle
        && tool.names_its_conversation()
        && let Some(why) = works.unproven()
    {
        writeln!(err, "Error: '{who}' was not stopped: {why}.")?;
        return Ok(Stop::Refused(CauseClass::Other));
    }
    if let Verdict::Other(id) = works {
        if parsed.route == Route::Peer {
            writeln!(
                err,
                "Error: the live conversation {id} differs from the recorded one. Nothing was stopped."
            )?;
            return Ok(Stop::Refused(CauseClass::Other));
        }
        let next = if parsed.ended.borrow().choice.is_some() {
            "which no record names after this move"
        } else {
            "no copy of the recorded one, which it opens now"
        };
        writeln!(err, "note: '{who}' works in conversation {id}, {next}.")?;
    }
    // The caller's last word under every lock: the effort leg reserves here.
    if !hook() {
        return Ok(Stop::Refused(CauseClass::Other));
    }
    // A stop that ends background tasks takes ITS last word after the
    // caller's, under every lock, immediately before the write: the send-lock
    // does not hold the keyboard, so a THIRD reading must prove what the two
    // did, at a fresh clock, and no client may have given the pane input since
    // the move began. Any gap refuses, and nothing was stopped.
    let ended = match (long, parsed.long_limit) {
        (Some(Ok(_)), Some(ask)) => {
            let third = transport::capture_pane(&target.server, &target.pane);
            let clients = transport::observe_clients(&target.server);
            let captures = [
                first_capture.as_deref(),
                second_capture.as_deref(),
                third.as_deref(),
            ];
            let viewing = (clients.as_deref(), target.pane.as_str());
            match long_limit_last_word(captures, ask, Timestamp::now().epoch(), viewing) {
                Ok(tasks) => tasks,
                Err(why) => {
                    writeln!(
                        err,
                        "Error: background task not proven at the stop ({why}) — once its box is \
                         empty and its background task may end, run: {} --stop-unknown — nothing \
                         was stopped. Nothing was reseated.",
                        owner_command(parsed)
                    )?;
                    return Ok(Stop::Refused(CauseClass::BackgroundTask));
                }
            }
        }
        _ => Vec::new(),
    };
    // THE ONLY WRITE. A tmux that refuses the argv leaves the tool running,
    // and says so in its own words rather than the timeout's.
    let (respawned, _) = transport::run_tmux_op(&crate::session_tmux::argv(
        &target.server,
        &Op::RespawnPane {
            pane: &target.pane,
            work_dir: &work_dir,
            command: &[],
        },
    ));
    if !respawned {
        writeln!(
            err,
            "Error: tmux would not respawn pane {} of '{}' — the tool is still running and \
             nothing was reseated.",
            target.pane, target.agent
        )?;
        return Ok(Stop::NotRespawned);
    }
    // The tool is gone, and its background tasks with it.
    parsed.ended.borrow_mut().tasks = ended;
    // A peer owes the owner the result even if the shell never comes back.
    if parsed.route == Route::Peer {
        parsed.ended.borrow_mut().left = Some(true);
    }
    let respawned_at = std::time::Instant::now();
    let tick = || {
        std::thread::sleep(STOP_POLL);
        respawned_at.elapsed()
    };
    let read = || {
        transport::observe_pane_probe(&target.server, &target.pane)
            .map(|probe| (probe, procs::snapshot()))
    };
    let wait = || wait_back_at_shell(tick, read);
    let idle = match progress {
        Some(progress) => progress.during(": checking that its shell is idle", wait),
        None => wait(),
    };
    if idle {
        return Ok(Stop::Stopped(agent_bin));
    }
    // PAST THE KILL and still not idle: say what holds the pane, because this
    // is the one refusal where the seat's tool has already been stopped. The
    // meta is untouched, so `relaunch` brings the seat back on the profile it
    // still records, and a second reseat is free to try again.
    let (holding, next) =
        stop_timeout_advice(transport::observe_pane_probe(&target.server, &target.pane).as_ref());
    writeln!(
        err,
        "Error: '{}' was stopped but pane {} is not back at an idle shell after {}s — {holding}. \
         Nothing was moved: '{}' still records its old profile, so {next}",
        target.agent,
        target.pane,
        (STOP_POLL * STOP_POLLS).as_secs(),
        target.agent
    )?;
    Ok(Stop::Failed)
}

/// The effort leg's actuator: restart `agent` IN PLACE on its own records —
/// the stop with `hook` as its last word, the dead proof, `_run`, all under the
/// lifecycle lock, recorded as no reseat or relaunch. `None`: nothing stopped.
pub(crate) fn restart_in_place(
    root: &Path,
    dir: &Path,
    session: &str,
    agent: &str,
    hook: &mut dyn FnMut() -> bool,
    err: &mut impl Write,
) -> io::Result<Option<bool>> {
    let Ok(target) = resolve(dir, agent, session) else {
        return Ok(None);
    };
    let Ok(_lifecycle) = crate::lifecycle::lock(root, session) else {
        return Ok(None);
    };
    let stop = StopPolicy::Proven;
    Ok(
        match restart_locked(dir, session, &target, stop, hook, err)? {
            Restarted::Kept(_) => None,
            Restarted::NotRespawned | Restarted::NotStarted => Some(false),
            Restarted::Started => Some(true),
        },
    )
}

/// What [`restart_locked`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Restarted {
    /// Nothing was stopped, for this reason.
    Kept(CauseClass),
    /// tmux would not end the tool, which still runs.
    NotRespawned,
    /// The tool was ended, and ae did not see it start again.
    NotStarted,
    Started,
}

/// [`restart_in_place`] for a caller that holds the lifecycle lock.
pub(crate) fn restart_locked(
    dir: &Path,
    session: &str,
    target: &Target,
    stop: StopPolicy,
    hook: &mut dyn FnMut() -> bool,
    err: &mut impl Write,
) -> io::Result<Restarted> {
    let locked = crate::meta::read_bytes(dir).unwrap_or_default();
    if !matches!(
        crate::meta::raw_composed_seat(&locked, &target.slot),
        Ok(None)
    ) || crate::meta::composed_held(&locked, &target.slot)
    {
        return Ok(Restarted::Kept(CauseClass::Other));
    }
    let parsed = Parsed {
        session: session.to_owned(),
        agent: target.agent.clone(),
        profile: crate::lifecycle::meta_value(&locked, &format!("profile.{}", target.slot)),
        client: None,
        tier: None,
        no_slim: false,
        implicit: false,
        stop,
        route: Route::Manual,
        bound: None,
        long_limit: None,
        expect: None,
        ended: std::cell::RefCell::default(),
    };
    match stop_running_tool(dir, target, &locked, &parsed, hook, err, None)? {
        Stop::Stopped(_) => {}
        Stop::NotRespawned => return Ok(Restarted::NotRespawned),
        Stop::Failed => return Ok(Restarted::NotStarted),
        Stop::NotRunning => return Ok(Restarted::Kept(CauseClass::Other)),
        Stop::Refused(class) => return Ok(Restarted::Kept(class)),
    }
    let Some(proven) = crate::seat_relaunch::prove_dead(dir, target, RESEAT_VERB, err)? else {
        return Ok(Restarted::NotStarted);
    };
    let started =
        crate::seat_relaunch::start(dir, target, &proven, Timestamp::now(), RESEAT_VERB, err)?;
    Ok(if matches!(started, Started::Running { .. }) {
        Restarted::Started
    } else {
        Restarted::NotStarted
    })
}

/// `ae reseat <session> <agent> --using <profile[@client]> [--stop-unknown]`.
///
/// # Errors
///
/// Only a failure to write `out` or `err`. Every refusal is an exit code.
pub(crate) fn run(
    root: &Path,
    world: Option<&crate::listing::World>,
    tail: &[String],
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if tail.iter().any(|word| word == request::CANCEL_FLAG) {
        return cancel_as_owner(root, tail, now, out, err);
    }
    let parsed = match parse(tail) {
        Ok(parsed) => parsed,
        Err(line) => return refuse_words(root, tail, &line, now, err),
    };
    let mut parsed = parsed;
    recorded_profile(root, &mut parsed);
    if parsed.profile.contains(':')
        && !parsed.implicit
        && crate::session_launch::name::is_session_name(&parsed.session)
    {
        let dir = crate::inventory::Roots::under(root)
            .sessions()
            .join(&parsed.session);
        let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
        match direct_move(&bytes, &parsed) {
            Ok(moving) => parsed.profile = moving.canonical.unwrap_or_default(),
            Err(why) => {
                writeln!(err, "Error: {why}")?;
                return Ok(EXIT_FAILED);
            }
        }
    }
    let caller = caller_of(&parsed.session, &mut parsed.ended.borrow_mut().slot);
    Ok(
        match run_parsed(root, world, &parsed, caller, now, &mut || true, out, err)? {
            Ended::Moved { .. } => 0,
            Ended::Held => crate::orchestrator_autostart::NEEDS_HUMAN,
            Ended::Refused(_) | Ended::Failed => EXIT_FAILED,
        },
    )
}

/// A tier-only move (`--fast` or `--no-fast` without `--using`) stays on the
/// profile AND the client the seat records: re-resolving the bare profile
/// could select its default account and lose the conversation the move keeps.
/// A seat the roster does not name leaves the profile empty, and the
/// admission refuses it by name as it refuses any unknown seat.
fn recorded_profile(root: &Path, parsed: &mut Parsed) {
    if !parsed.profile.is_empty() || !crate::session_launch::name::is_session_name(&parsed.session)
    {
        return;
    }
    let dir = crate::inventory::Roots::under(root)
        .sessions()
        .join(&parsed.session);
    let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let Some(seated) = meta.roster().iter().find(|row| row.name == parsed.agent) else {
        return;
    };
    parsed.profile = seated.profile.clone().unwrap_or_default();
    if parsed.profile.contains(':') {
        return;
    }
    parsed.client = match &seated.client {
        crate::meta::RecordedClient::Label(label) => Some(label.clone()),
        _ => None,
    };
}

/// Who may withdraw the orchestrator's queued request from outside its seat:
/// a shell outside ae, or a plain shell inside tmux, both of which carry no
/// `@ae_agent`. Any other seat is refused; `Some` is that refusal.
fn owner_cancel_refusal(caller: &Caller) -> Option<&'static str> {
    (!caller.display.is_empty()).then_some(
        "Error: only the orchestrator seat itself, or a shell outside ae, withdraws a \
         queued reseat. Nothing was changed.",
    )
}

/// `ae reseat <session> <agent> --cancel` from outside the seat: a shell
/// outside ae (the owner) may withdraw the orchestrator's queued request, and
/// no other seat may ([`owner_cancel_refusal`]). The proved seat's own
/// withdrawal never reaches here.
fn cancel_as_owner(
    root: &Path,
    tail: &[String],
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (session, agent) = match request::cancel_names(tail) {
        Ok(names) => names,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let refusal = match caller_of(session, &mut String::new()) {
        Err(line) => Some(line),
        Ok(caller) => owner_cancel_refusal(&caller).map(str::to_owned),
    };
    if let Some(line) = refusal {
        writeln!(err, "{line}")?;
        return Ok(EXIT_FAILED);
    }
    let sessions = crate::inventory::Roots::under(root).sessions().to_owned();
    if !crate::session_launch::name::is_session_name(session) {
        writeln!(
            err,
            "Error: no session named '{session}' that ae could read."
        )?;
        return Ok(EXIT_FAILED);
    }
    let Ok(dir) = crate::doors::canonical_strict_dir(&sessions.join(session)) else {
        writeln!(
            err,
            "Error: no session named '{session}' that ae could read."
        )?;
        return Ok(EXIT_FAILED);
    };
    request::cancel(&dir, (session, agent), ("human", ""), now, out, err)
}

/// A return has its own chain proof. A limit or headroom choice belongs
/// only to the source whose pressure the leg judged.
pub(crate) enum AutomaticMove {
    Return(crate::autoreseat::leg::Expect),
    Pressure {
        slot: String,
        profile: Option<String>,
        client: crate::meta::RecordedClient,
        launch: Result<Option<String>, &'static str>,
    },
}

/// Move `agent` of `session` to `profile` AS THE WATCHDOG: both `reseat`
/// records name it, and a running tool is stopped only on a proven frame.
///
/// No caller rule: the leg that asks is ae's own, run from the watchdog. A
/// limit episode's move names its episode in `long_limit`, and only such a move
/// may end the seat's background tasks. The report also names the launch the
/// move minted and whether the watchdog owns its continuation.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the verb's own inputs, spelled out rather than bundled"
)]
pub(crate) fn run_as_watchdog(
    root: &Path,
    world: Option<&crate::listing::World>,
    session: &str,
    agent: &str,
    profile: &str,
    now: Timestamp,
    urgent: Option<&mut dyn FnMut() -> bool>,
    long_limit: Option<LongLimit>,
    automatic: AutomaticMove,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<(Ended, Reported)> {
    let mut open = || true;
    let (stop, hook): (_, &mut dyn FnMut() -> bool) = match urgent {
        Some(hook) => (StopPolicy::QuietStart, hook),
        None => (StopPolicy::Proven, &mut open),
    };
    // A chain root that carried a client returns as that pair, through the
    // gate `reseat --using profile@client` takes (#296 follow-up 4).
    let (profile, client) = crate::session_launch::split_profile_client(profile)
        .unwrap_or_else(|| (profile.to_owned(), None));
    let parsed = Parsed {
        session: session.to_owned(),
        agent: agent.to_owned(),
        profile,
        client,
        tier: None,
        no_slim: false,
        implicit: false,
        stop,
        route: Route::Automatic,
        bound: None,
        long_limit,
        expect: Some(automatic),
        ended: std::cell::RefCell::default(),
    };
    let caller = Caller {
        pane: crate::doors::calling_pane_id(),
        display: crate::watchdog::WATCHDOG_ACTOR.to_owned(),
    };
    let ended = run_parsed(root, world, &parsed, Ok(caller), now, hook, out, err)?;
    let reported = parsed.ended.take();
    Ok((ended, reported))
}

/// Move the orchestrator's seat to the profile its own queued request names,
/// AS THE WATCHDOG and through the one executor: the binding first under the
/// lifecycle lock, then every orchestrator guard an automatic move takes, and
/// none of the automatic policy ([`Route::Requested`]). A frame is stopped
/// only when proven, and never on `--stop-unknown`.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub(crate) fn run_requested(
    root: &Path,
    world: Option<&crate::listing::World>,
    (session, agent, profile): (&str, &str, &str),
    bound: Binding,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<(Ended, Reported)> {
    let (profile, client) = crate::session_launch::split_profile_client(profile)
        .unwrap_or_else(|| (profile.to_owned(), None));
    let parsed = Parsed {
        session: session.to_owned(),
        agent: agent.to_owned(),
        profile,
        client,
        tier: None,
        no_slim: false,
        implicit: false,
        stop: StopPolicy::Proven,
        route: Route::Requested,
        bound: Some(bound),
        long_limit: None,
        expect: None,
        ended: std::cell::RefCell::default(),
    };
    let caller = Caller {
        pane: crate::doors::calling_pane_id(),
        display: crate::watchdog::WATCHDOG_ACTOR.to_owned(),
    };
    let ended = run_parsed(
        root,
        world,
        &parsed,
        Ok(caller),
        now,
        &mut || true,
        out,
        err,
    )?;
    let reported = parsed.ended.take();
    Ok((ended, reported))
}

/// The session a reseat from the orchestrator seat names, when it is a move
/// ([`run_as_orchestrator`] may take it) rather than a withdrawal or an argv
/// the parse refuses; `None` leaves the argv to the seat's own request path,
/// which says what is wrong with it.
#[must_use]
pub(crate) fn moved_session(tail: &[String]) -> Option<String> {
    if tail.iter().any(|word| word == request::CANCEL_FLAG) {
        return None;
    }
    parse(tail).ok().map(|parsed| parsed.session)
}

const NO_STANDING_LIMIT: &str = "Error: no current limit was proven on the same orchestrator seat. Check its window before using ae orchestrator --restart.";

/// One live orchestrator start and the main tool a lead intends to move.
/// A second lead must not inherit the first tool's limit on the same pane.
#[derive(PartialEq, Eq)]
struct PeerTarget {
    start: crate::tmux::SessionStamp,
    server: ServerId,
    pane: String,
    launch: String,
}

impl PeerTarget {
    fn read(root: &Path, census: Census, parsed: &Parsed) -> Option<Self> {
        use crate::lifecycle::{bound, sessions_dir};
        let name = census(root).ok()??;
        if name != parsed.session {
            return None;
        }
        let dir = sessions_dir(root).join(&name);
        let bytes = crate::meta::read_bytes(&dir).ok()?;
        let value = |key| std::str::from_utf8(crate::meta::sole_value(&bytes, key)?).ok();
        let pane = value("main_pane")?;
        crate::meta::dispatcher_proof(&bytes, root, "main", &parsed.agent, Some(pane)).ok()?;
        let bound::Proof::Proven { server, stamp } =
            bound::prove(&dir, &name, value("session_id")?, "reseat")
        else {
            return None;
        };
        Some(Self {
            start: stamp,
            server,
            pane: pane.to_owned(),
            launch: value("launch_id.main")?.to_owned(),
        })
    }

    fn matches(&self, seat: &Target) -> bool {
        seat.slot == "main" && seat.pane == self.pane && seat.server == self.server
    }
}

/// A peer names only the orchestrator main and a destination profile.
pub(crate) struct PeerMove {
    parsed: Parsed,
    census: Census,
    target: PeerTarget,
}

impl PeerMove {
    pub(crate) fn prove(root: &Path, census: Census, own: &str, tail: &[String]) -> Option<Self> {
        let mut parsed = parse(tail).ok()?;
        let target = PeerTarget::read(root, census, &parsed)?;
        if target.start.uuid == own {
            return None;
        }
        parsed.route = Route::Peer;
        Some(Self {
            parsed,
            census,
            target,
        })
    }

    /// Before even settling a copy, recheck the census, the live stamp and
    /// the named pane under the lifecycle lock.
    fn current(&self, root: &Path, seat: &Admitted<'_>) -> bool {
        let parsed = &self.parsed;
        self.target.matches(&seat.target)
            && PeerTarget::read(root, self.census, parsed).as_ref() == Some(&self.target)
            && resolve(&seat.dir, &parsed.agent, &parsed.session)
                .is_ok_and(|at| self.target.matches(&at))
    }

    pub(crate) fn run(
        mut self,
        root: &Path,
        world: &crate::listing::World,
        (display, pane): (&str, &str),
        out: &mut impl Write,
        err: &mut impl Write,
    ) -> io::Result<u8> {
        let parsed = &mut self.parsed;
        if parsed.stop != StopPolicy::Proven
            || parsed.tier.is_some()
            || parsed.no_slim
            || parsed.ended.borrow().choice.is_some()
        {
            writeln!(
                err,
                "Error: a peer move takes only --using, without --stop-unknown, --conversation, --fast or --no-fast."
            )?;
            return Ok(EXIT_USAGE);
        }
        parsed.stop = StopPolicy::Limit;
        let caller = Caller {
            pane: Some(pane.to_owned()),
            display: display.to_owned(),
        };
        let ask = Ask {
            root,
            world: Some(world),
            parsed: &self.parsed,
            now: Timestamp::now(),
        };
        let ended = move_seat(&ask, Ok(caller), Some(&self), &mut || true, out, err);
        let moved = matches!(ended, Ok(Ended::Moved { .. }));
        if moved || self.parsed.ended.borrow().left == Some(true) {
            let now = Timestamp::now();
            let to = using(&self.parsed);
            let dir = crate::lifecycle::sessions_dir(root).join(&self.parsed.session);
            let journal = crate::store::open(&dir);
            let text = if moved {
                format!("{display} moved the orchestrator to {to} at its usage limit.")
            } else {
                let text = format!(
                    "{display} stopped the orchestrator's tool at its usage limit. The move to {to} did not finish. Check its window."
                );
                let agent = &self.parsed.agent;
                let mut row = EventFields::new(
                    now,
                    display,
                    RESEAT_ACTION,
                    agent,
                    "",
                    "",
                    "",
                    "main",
                    "",
                    &text,
                    "",
                );
                row.target_pane = &self.target.pane;
                row.caller_pane = pane;
                if let Err(why) = journal.append_event(&tracked::event_line(&row)) {
                    writeln!(err, "Warning: ae could not record the failed move ({why}).")?;
                }
                text
            };
            let notice = tracked::chat_line_for(now, "ae:reseat", "", "", &text);
            if let Err(why) = journal.append_event(&notice) {
                writeln!(err, "Warning: ae could not record the notice ({why}).")?;
            }
        }
        if let Err(Halt::Io(why)) = ended {
            return Err(why);
        }
        Ok(if moved { 0 } else { EXIT_FAILED })
    }
}

/// `ae reseat <other session> <agent> --using <profile[@client]>` from the
/// PROVED orchestrator seat: a seat of ANOTHER session, moved as a human's
/// reseat moves it — every gate of [`Route::Manual`] — but stopped ONLY on the
/// vendor's usage limit proven on two readings ([`StopPolicy::Limit`]), and
/// only where its conversation travels ([`dispatched_gate`]). `--stop-unknown`
/// is refused before the target's lifecycle lock and any stop. Every refusal
/// ends with the command the owner runs instead; a move is recorded in the
/// target's journal as [`tracked::ORCHESTRATOR_DISPLAY`] with the seat's pane,
/// and told to the target's lead pair through that session's own `send` helper.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub(crate) fn run_as_orchestrator(
    root: &Path,
    world: Option<&crate::listing::World>,
    tail: &[String],
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let mut parsed = match parse(tail) {
        Ok(parsed) => parsed,
        Err(line) => return refuse_words(root, tail, &line, now, err),
    };
    // The owner replays the command as typed: a tier-only move stays one.
    let owner = owner_command(&parsed);
    if parsed.ended.borrow().choice.is_some() {
        let who =
            "the orchestrator seat never names a conversation — the owner runs, in the owner's";
        writeln!(
            err,
            "Error: {who} own terminal: {owner}. Nothing was changed."
        )?;
        return Ok(EXIT_USAGE);
    }
    let dir = crate::lifecycle::sessions_dir(root).join(&parsed.session);
    let Ok(_producer) = crate::store::binding::producer(&dir, None) else {
        writeln!(
            err,
            "ae: reseat refused because the original session could not be proved"
        )?;
        return Ok(EXIT_FAILED);
    };
    recorded_profile(root, &mut parsed);
    if parsed.stop != StopPolicy::Proven {
        writeln!(
            err,
            "ae: reseat REFUSED — the orchestrator seat never passes --stop-unknown: it moves a \
             seat of another session only on the vendor's usage-limit line, proven on two \
             readings. The owner runs, in the owner's own terminal: {owner} --stop-unknown. \
             Nothing was changed."
        )?;
        return Ok(EXIT_USAGE);
    }
    parsed.stop = StopPolicy::Limit;
    parsed.route = Route::Dispatched;
    // No hand at the command line: no Busy refusal names a flag to it.
    parsed.ended = std::cell::RefCell::default();
    let caller = Caller {
        pane: crate::doors::calling_pane_id(),
        display: tracked::ORCHESTRATOR_DISPLAY.to_owned(),
    };
    Ok(
        match run_parsed(
            root,
            world,
            &parsed,
            Ok(caller),
            now,
            &mut || true,
            out,
            err,
        )? {
            Ended::Moved { .. } => {
                let text = format!(
                    "ae/orchestrator reseated {} of {} to {owner_to} at its proven vendor limit; \
                     the session journal holds the reseat record.",
                    parsed.agent,
                    parsed.session,
                    owner_to = using(&parsed)
                );
                tell_lead_pair(&dir, &parsed.session, &parsed.agent, &text);
                0
            }
            Ended::Refused(_) => {
                writeln!(err, "The owner runs, in the owner's own terminal: {owner}")?;
                EXIT_FAILED
            }
            Ended::Held => crate::orchestrator_autostart::NEEDS_HUMAN,
            Ended::Failed => EXIT_FAILED,
        },
    )
}

/// The `--using` value as typed: the profile, with its client when one was.
fn using(parsed: &Parsed) -> String {
    parsed.client.as_deref().map_or_else(
        || parsed.profile.clone(),
        |client| format!("{}@{client}", parsed.profile),
    )
}

/// PURE: the reseat a refusal gives back to repeat, each argv word kept
/// literally: bare where it is a plain name, else single-quoted, because the
/// words reach here before any is known to name a session, a seat or a
/// profile. A caller's extra flag goes last, where the notice cuts. A tier flag rides along, and a tier-only
/// command (no `--using`) stays one: a bare replay would change no tier.
fn owner_command(parsed: &Parsed) -> String {
    command(parsed, parsed.ended.borrow().choice.as_ref())
}

/// [`owner_command`], for the conversation `named`.
fn command(parsed: &Parsed, named: Option<&choice::Word>) -> String {
    let mut line = format!(
        "ae reseat {} {}",
        pasteable(&parsed.session),
        pasteable(&parsed.agent)
    );
    if let Some(word) = named {
        line.push_str(&word.flag());
    }
    if !parsed.profile.is_empty() && !parsed.implicit {
        line.push_str(" --using ");
        line.push_str(&pasteable(&using(parsed)));
    }
    if parsed.no_slim {
        line.push_str(" --no-slim");
    }
    if let Some((_, flag)) = parsed.tier {
        line.push(' ');
        line.push_str(flag);
    }
    line
}

/// PURE: `word` as a shell reads it back byte for byte — bare when it is a
/// plain name (a letter or digit, then letters, digits, `_`, `-`, `.` or
/// `@`), else [`crate::words::shell_quote`]d.
fn pasteable(word: &str) -> String {
    let plain = word
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && word
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '@'));
    if plain {
        word.to_owned()
    } else {
        crate::words::shell_quote(word)
    }
}

/// Tell the moved seat's lead pair and its spawner `text`, each through the
/// target session's own `send` helper bound to the incarnation the meta records
/// now — the recipients and the bound delivery the auto path tells its endings
/// with ([`crate::autoreseat::recipients`]), sent from this process, so each
/// message is the orchestrator seat's own and no automatic record is written.
/// A recipient the helper refuses is the helper's to say; the move is already
/// durable.
fn tell_lead_pair(dir: &Path, session: &str, agent: &str, text: &str) {
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let roster = meta.roster();
    let slot_of = |name: &str| {
        roster
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.slot.clone())
    };
    let Some(slot) = slot_of(agent) else {
        return;
    };
    let events = crate::watchdog_daemon::read_events(dir);
    let lead_pair = crate::lifecycle::meta_value(&bytes, "layout") == "lead-pair";
    let spawner = crate::autoreseat::spawner(&events, session, &slot, agent);
    for recipient in crate::autoreseat::recipients(roster, lead_pair, &slot, spawner) {
        let Some(at) = slot_of(&recipient) else {
            continue;
        };
        let Ok(members) = tracked::expected_members(&at, tracked::launch_row(&bytes, &at)) else {
            continue;
        };
        let stamp = crate::store::binding::outgoing();
        let mut env = members.to_vec();
        env.push((crate::store::binding::MEMBER, stamp.as_str()));
        let _ = transport::deliver(&dir.join("send"), &recipient, text, false, &env);
    }
}

/// A profile as a reseat to it would launch it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    /// The model its `--model` flag pins, when it pins one.
    pub(crate) pin: Option<String>,
    /// The tool whose pin rule reads `pin`.
    pub(crate) tool: ToolKind,
    /// A `profile@client` pair's proven account as the quota observation
    /// keys it, which its readings are matched by; `None` for a bare profile,
    /// whose readings are matched by its name.
    pub(crate) identity: Option<crate::quota::RecordedIdentity>,
    /// The vendor block that stands on the one scope a launch of `name` is in
    /// ([`scope_blocked`]), or `None`: a candidate the chooser skips, never
    /// one it fails to resolve.
    pub(crate) block: Option<crate::vendorblock::Record>,
}

/// The vendor block on the ONE scope the seat whose session dir is `dir` would
/// run `profile` in (on the client `client` names, for a `profile@client`
/// move), read from the session's own config and the fleet state root
/// (`dir`'s grandparent) at `now`. The scope mapping is the spawn's
/// ([`crate::vendorblock::profile_block`]), so a reseat refuses exactly the
/// profiles a spawn would. A config ae cannot read is no block here: the move
/// refuses it on its own words.
pub(crate) fn scope_blocked(
    dir: &Path,
    bytes: &[u8],
    profile: &str,
    client: Option<&str>,
    now: i64,
) -> Option<crate::vendorblock::Record> {
    let root = dir.parent()?.parent()?;
    if let Some((label, _)) = profile.split_once(':') {
        let cfg = crate::lifecycle::meta_value(bytes, "config");
        let request =
            crate::compose::resolve(profile, Path::new(&cfg), crate::doors::home().as_deref())
                .ok()?;
        return crate::vendorblock::block(
            root,
            &crate::vendorblock::Scope::new(label, request.tool(), None),
            now,
        );
    }
    // A `profile@client` pair launches what the global file alone says
    // ([`resolve_pair`]), so its scope is judged on that file too: a project
    // overlay that renames a pair's provider must not move the check.
    let cfg = match client {
        Some(_) => {
            let global = crate::lifecycle::meta_value(bytes, "config");
            if global.is_empty() {
                return None;
            }
            crate::config::read_identity(Some(Path::new(&global)), None).ok()?
        }
        None => identity_config(dir, bytes).ok()?,
    };
    crate::vendorblock::profile_block(&cfg, root, profile, client, now)
}

/// `name` for the seat whose session dir is `dir`, resolved exactly as a
/// reseat to it would resolve it, or `None` when it does not resolve.
pub(crate) fn resolved(dir: &Path, name: &str) -> Option<Resolved> {
    resolution(dir, name, "").ok()
}

/// `name` — a bare profile, or a `profile@client` pair through the one pair
/// gate a `reseat --using profile@client` takes ([`resolve_pair`]: approval,
/// definitions, the same-known-adapter gate, the store proof and the account)
/// — resolved for the seat `agent` of the session whose dir is `dir`, or the
/// refusal that move would print.
pub(crate) fn resolution(dir: &Path, name: &str, agent: &str) -> Result<Resolved, String> {
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let moving = moving_named(dir, &bytes, name, agent)?;
    let identity = moving
        .pair
        .as_ref()
        .and(moving.account.as_ref())
        .and_then(|account| account.identity(moving.tool));
    let block = crate::session_launch::split_profile_client(name).and_then(|(profile, label)| {
        let now = crate::time::Timestamp::now().epoch();
        scope_blocked(dir, &bytes, &profile, label.as_deref(), now)
    });
    Ok(Resolved {
        pin: moving.pin,
        tool: moving.tool,
        identity,
        block,
    })
}

/// Only a resolved command can lack a slim form. Leave an unresolved
/// destination to the usual checks so a return keeps the pair gate's reason.
pub(crate) fn lacks_slim(dir: &Path, bytes: &[u8], name: &str, agent: &str, slot: &str) -> bool {
    let Ok(Some(form)) = crate::meta::raw_seat_slim(bytes, slot) else {
        return false;
    };
    moving_named(dir, bytes, name, agent).is_ok_and(|moving| {
        slim_destination(bytes, slot, &form, &moving, Route::Automatic).is_err()
    })
}

/// `name` resolved for the seat `agent`: a bare profile, or a `profile@client`
/// pair through the one pair gate ([`resolve_pair`]).
fn moving_named(dir: &Path, bytes: &[u8], name: &str, agent: &str) -> Result<Moving, String> {
    match crate::session_launch::split_profile_client(name) {
        Some((profile, Some(label))) => resolve_pair(None, bytes, &profile, &label, agent),
        Some((profile, None)) => resolve_profile(dir, bytes, &profile, agent),
        None => Err(format!(
            "Error: '{name}' is neither a profile nor one profile@client pair. Nothing was \
             reseated."
        )),
    }
}

/// A REQUESTED move's adapter rule (lead's ruling), on its own and apart from
/// [`travels`]: the destination runs the seat's RECORDED binary, so the same
/// adapter, and that adapter's conversation is a portable file set. A keep on
/// a nonportable tool's own store passes [`travels`] and is refused here. Asked
/// when the request is queued and again under the executor's lifecycle lock.
///
/// # Errors
///
/// The refusal's words.
pub(crate) fn portable_same_adapter(
    dir: &Path,
    bytes: &[u8],
    slot: &str,
    name: &str,
) -> Result<(), String> {
    let recorded = crate::lifecycle::meta_value(bytes, &format!("agent_bin.{slot}"));
    let seated = crate::lifecycle::meta_value(bytes, &format!("seat.{slot}"));
    let moving = moving_named(dir, bytes, name, &seated)?;
    if recorded.is_empty() || moving.binary != recorded {
        return Err(format!(
            "'{name}' runs binary '{}', not the seat's recorded '{recorded}': another adapter, \
             so the conversation would not travel",
            moving.binary
        ));
    }
    if ToolKind::from_binary_name(&recorded) != moving.tool
        || moving.tool.adapter().carry == crate::tool::CarrySpec::NotPortable
    {
        return Err(format!(
            "the adapter of '{recorded}' does not carry a conversation as portable files"
        ));
    }
    Ok(())
}

/// How a move to `name` keeps the seat's conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Travels {
    /// The same tool in the same account resumes it ([`keeps`]).
    Kept,
    /// The same tool in another account resumes it once ae copies it
    /// ([`crate::carry`]).
    Carried,
}

/// Would a move of the seat at `slot` to `name` go on in the SAME
/// conversation? Read from the seat's records (`bytes`), never from what a
/// tool shows: the move must keep it ([`keeps`]) with the conversation PROVEN
/// in its store, or carry it ([`carry_plan`]) with the conversation PROVEN in
/// the store it leaves. A probe that cannot check counts as no proof, so a
/// tool whose store ae has not measured never travels.
///
/// The leg asks it of every candidate of an orchestrator's seat, and the move
/// asks it again under the lifecycle lock, so both judge by one rule. The
/// carry's own walk ([`crate::carry::Mode::Check`]) still runs before the stop.
///
/// # Errors
///
/// Why the conversation would not travel, in words a hold can carry.
pub(crate) fn travels(dir: &Path, bytes: &[u8], slot: &str, name: &str) -> Result<Travels, String> {
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(bytes));
    let Some(row) = meta.roster().iter().find(|row| row.slot == slot) else {
        return Err(format!("no seat at slot {slot}"));
    };
    let moving = moving_named(dir, bytes, name, &row.name)?;
    let value = |key: &str| crate::lifecycle::meta_value(bytes, &format!("{key}.{slot}"));
    let prior = value("harness_session");
    if let Some(who) = crate::conversation::holder(dir, slot, &prior) {
        return Err(format!("{who} records {prior}"));
    }
    let work_dir = crate::seat_relaunch::seat_work_dir(bytes, slot)?;
    let found = |home: &Path| {
        crate::run::probe_in(
            moving.tool,
            &prior,
            &crate::launch_cmd::Resolved::Path(home.to_path_buf()),
            Some(Path::new(&work_dir)),
        ) == crate::conversation::Probe::Found
    };
    let from_command = recorded_command(dir, bytes, row);
    let keeping = keeps(&Keep {
        from_binary: &value("agent_bin"),
        to_binary: &moving.binary,
        tool: moving.tool,
        id: &prior,
        from_home: &value("config_home"),
        from_base: &value("config_home_base"),
        to_home: (moving.account.as_ref())
            .map(|account| (account.row.as_str(), account.base.as_deref())),
        from_command: from_command.as_deref(),
        to_command: &moving.command,
        same_seat_tier: false,
    });
    if keeping {
        return match moving.account.as_ref() {
            Some(account) if found(&account.path) => Ok(Travels::Kept),
            _ => Err(format!("conversation {prior} is not proven in its store")),
        };
    }
    let Some(plan) = carry_plan(bytes, slot, &moving, &prior, &work_dir) else {
        return Err(format!("'{name}' would start a fresh conversation"));
    };
    if !found(plan.homes().0) {
        return Err(format!(
            "conversation {prior} is not proven in {}",
            plan.homes().0.display()
        ));
    }
    // The carry's own read-only walk, so a destination that holds a forked
    // copy is passed over here rather than chosen and refused every round.
    crate::carry::run(&plan, crate::carry::Mode::Check)
        .map(|_| Travels::Carried)
        .map_err(|why| format!("conversation {prior} cannot be carried ({why})"))
}

/// The move itself, from a parsed argv and the caller rule's verdict. Every
/// ending says what became of the seat.
#[allow(
    clippy::too_many_arguments,
    reason = "the verb's own inputs, spelled out rather than bundled"
)]
fn run_parsed(
    root: &Path,
    world: Option<&crate::listing::World>,
    parsed: &Parsed,
    caller: Result<Caller, String>,
    now: Timestamp,
    hook: &mut dyn FnMut() -> bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Ended> {
    let ask = Ask {
        root,
        world,
        parsed,
        now,
    };
    match move_seat(&ask, caller, None, hook, out, err) {
        Ok(ended) | Err(Halt::End(ended)) => {
            choice::left(parsed, ended, err)?;
            Ok(ended)
        }
        Err(Halt::Io(why)) => Err(why),
    }
}

/// The verb's read-only inputs, asked of by every step.
struct Ask<'a> {
    root: &'a Path,
    world: Option<&'a crate::listing::World>,
    parsed: &'a Parsed,
    now: Timestamp,
}

/// Why a step ended the move early: the ending it decided, its refusal
/// already printed, or a stream that would not take that refusal.
enum Halt {
    End(Ended),
    Io(io::Error),
}

impl From<io::Error> for Halt {
    fn from(why: io::Error) -> Self {
        Self::Io(why)
    }
}

/// Only a positively absent token is legacy. A damaged row on either
/// side proves nothing, even when both reads report the same damage.
fn source_launch(bytes: &[u8], slot: &str) -> Result<Option<String>, &'static str> {
    use tracked::LaunchRow;
    match tracked::launch_row(bytes, slot) {
        LaunchRow::Legacy => Ok(None),
        LaunchRow::Token(token) => Ok(Some(token.to_owned())),
        LaunchRow::Damaged(why) => Err(why),
    }
}

impl AutomaticMove {
    pub(crate) fn pressure(bytes: &[u8], seat: &crate::meta::RosterEntry) -> Self {
        Self::Pressure {
            slot: seat.slot.clone(),
            profile: seat.profile.clone(),
            client: seat.client.clone(),
            launch: source_launch(bytes, &seat.slot),
        }
    }

    fn source_refusal(&self, seat: &Admitted<'_>) -> Option<String> {
        let Self::Pressure {
            slot,
            profile,
            client,
            launch,
        } = self
        else {
            return None;
        };
        let changed = "Error: the automatic move can no longer prove its original seat.";
        let Ok(bytes) = crate::meta::read_bytes(&seat.dir) else {
            return Some(changed.to_owned());
        };
        let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        if seat.target.slot != *slot
            || *client == crate::meta::RecordedClient::Invalid
            || locked_source(&bytes, slot) != seat.from
            || source_launch(&bytes, slot) != *launch
            || !meta.roster().iter().any(|row| {
                row.slot == *slot
                    && row.name == seat.target.agent
                    && row.profile == *profile
                    && row.client == *client
            })
        {
            Some(changed.to_owned())
        } else if launch.is_ok() {
            None
        } else if crate::autoreseat::leg::is_orchestrator_main(&bytes, slot)
            && crate::meta::sole_value(&bytes, &format!("launch_id.{slot}")) == Some(b"")
        {
            Some(missing_guard(&seat.target.agent))
        } else {
            Some(changed.to_owned())
        }
    }
}

/// Bind a peer's authority to the same start before settling any conversation.
fn lock_seat(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    peer: Option<&PeerMove>,
    err: &mut impl Write,
) -> Result<std::fs::File, Halt> {
    // THE LOCK, taken the way every lifecycle writer takes it: the dead proof,
    // the seed, the slot cleanup, the meta move and the paste are ONE
    // transaction, so no stop, compact, relaunch or second reseat interleaves.
    let Ok(lifecycle) = crate::lifecycle::lock(ask.root, &ask.parsed.session) else {
        writeln!(
            err,
            "Error: another lifecycle operation holds '{}' — it waited and gave up. Try again \
             once that finishes.",
            ask.parsed.session
        )?;
        return Err(Halt::End(Ended::Refused(CauseClass::Lock)));
    };
    if ask.parsed.route == Route::Peer && !peer.is_some_and(|order| order.current(ask.root, seat)) {
        writeln!(err, "{NO_STANDING_LIMIT}")?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    if let Some(chosen) = &ask.parsed.expect
        && let Some(reason) = chosen.source_refusal(seat)
    {
        writeln!(err, "{reason}")?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    Ok(lifecycle)
}

/// The order is the contract (the module docs): every step below is called
/// once, in this order, and a step that ends the move has said why.
fn move_seat(
    ask: &Ask<'_>,
    caller: Result<Caller, String>,
    peer: Option<&PeerMove>,
    hook: &mut dyn FnMut() -> bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<Ended, Halt> {
    let seat = admit(ask, caller, err)?;
    let lifecycle = lock_seat(ask, &seat, peer, err)?;
    // What the records say NOW, under the lock: the stop reads the working copy
    // from it, and the audit line reads the conversation the predecessor holds,
    // which is the copy the running tool went on in, if it did.
    choice::settle(ask, &seat, err)?;
    let snapshot = crate::meta::read_bytes(&seat.dir);
    // Keep this proof across the stop and copy. A later read can already
    // name a successor with the same agent name on the same slot.
    let (locked, proven) = check_source(ask, &seat, snapshot.as_deref(), err)?;
    let prepared = prepare(ask, &seat, locked, err)?;
    let mut at = Record {
        caller: &seat.caller,
        now: ask.now,
        from: &seat.from,
        to: &seat.to,
        prior: &prepared.prior,
        // Filled in once the carry question is answered, below. Every record
        // written before that is a STOP, and a stop names no conversation at
        // all ([`Mentions`]), so no record can carry this placeholder into an
        // audit line.
        carry: Carried::No,
        from_store: crate::seat_relaunch::recorded_store(&crate::lifecycle::meta_value(
            locked,
            &format!("config_home.{}", seat.target.slot),
        ))
        .to_owned(),
    };
    if let Some(choice) = &prepared.choice {
        at.from_store = choice.home.display().to_string();
    }
    // Both cross-session moves and a named conversation stage the strict
    // resume record after the frame proof, under every lock, before the kill.
    // Automatic and requested moves already staged theirs in orchestrator_gate.
    let stage_at_stop =
        prepared.successor.is_some() || matches!(ask.parsed.route, Route::Peer | Route::Dispatched);
    let staged = prepared
        .guard
        .as_ref()
        .map(|guard| guard.successor.as_str())
        .or(prepared.successor.as_deref());
    let mut progress = SeatWait::new(&seat.target.agent, &seat.target.slot);
    let mut staging = Vec::new();
    let stopped = {
        let mut last_word = || {
            hook()
                && (!stage_at_stop
                    || staged.is_some_and(|successor| {
                        stage_guard(&seat, locked, (&prepared.prior, successor), &mut staging)
                            .is_ok()
                    }))
        };
        stop_and_prove_dead(ask, &seat, locked, &at, &mut last_word, err, &mut progress)
    };
    err.write_all(&staging)?;
    let (before, broke) = stopped?;
    let (work_dir, travel) = before.travel(&seat, locked, &prepared, broke, out, err)?;
    at.carry = travel.carried.clone();
    let seed = build_seed(ask, &seat, &travel, broke, err)?;
    clear_launch_files(&seat, &travel, broke, err)?;
    let after = publish_move(
        ask,
        &seat,
        &travel,
        (&prepared, staged, proven),
        work_dir,
        broke,
        err,
    )?;
    choice::published(ask.parsed, prepared.choice, out)?;
    // What the seat was before its new tool starts: the turn of a refresh is judged by it.
    let held = crate::session_launch::held(&seat.dir, &seat.target.slot);
    let started = progress.during(": its tool has not started yet", || {
        crate::seat_relaunch::start(&seat.dir, &seat.target, &after, ask.now, RESEAT_VERB, err)
    })?;
    // PAST THE LOCK before any readiness wait: a gated turn blocks up to 45s,
    // and nothing else may be held out of the session's lifecycle for that.
    // An orchestrator's chat admission goes with it: the new tool has started.
    drop(prepared.guard);
    drop(lifecycle);
    let (dir, target, profile) = (&seat.dir, &seat.target, &ask.parsed.profile);
    match started {
        // Nothing reached the pane and the refusing site already said why. The
        // meta HAS moved, so the next step is named rather than left implicit.
        Started::NotPasted => {
            writeln!(
                err,
                "  '{}' records profile '{profile}' now — `relaunch {}` starts it.",
                target.agent, target.agent
            )?;
            Ok(Ended::Failed)
        }
        Started::NotSeen => Ok(not_seen(
            &seat,
            profile,
            seed.as_deref(),
            &mut at,
            out,
            err,
        )?),
        Started::Running { resuming_seat } => Ok(finish(
            dir,
            target,
            &after,
            (resuming_seat, &held),
            ask.parsed,
            seed.as_deref(),
            &mut at,
            &seat.from_command.as_ref().map_or_else(String::new, |from| {
                kept_change(from, &seat.moving.command, seat.moving.tool)
            }),
            out,
            err,
            &mut progress,
        )?),
    }
}

/// The seat this move is about, every fact of it resolved BEFORE the lock.
struct Admitted<'w> {
    /// The session as the caller's world enumerated it, for the seed pack.
    entry: &'w crate::digest::SessionEntry,
    dir: PathBuf,
    caller: Caller,
    /// The profile the seat recorded BEFORE the move, as the two messages that
    /// say what a half-finished move left behind spell it.
    was: String,
    /// The record's `from` and `to`: each profile with the client it runs on,
    /// `profile@client`, and the bare profile where there is none. Text a human
    /// reads; no reader parses a profile name out of it.
    from: String,
    to: String,
    moving: Moving,
    /// The command the recorded profile resolves to now, for the keep question.
    from_command: Option<String>,

    target: Target,
}

impl Admitted<'_> {
    fn discard(&self) -> bool {
        self.from.contains(':') && self.from_command.is_none()
    }
}

fn move_identity(bytes: &[u8], slot: &str) -> Vec<Option<Vec<u8>>> {
    [
        "launch_id",
        "agent_bin",
        "profile",
        "client",
        "config_home",
        "config_home_base",
        "harness_session",
    ]
    .map(|field| crate::meta::sole_value(bytes, &format!("{field}.{slot}")).map(<[u8]>::to_vec))
    .into()
}

fn check_source<'a>(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    snapshot: Result<&'a [u8], &io::Error>,
    err: &mut impl Write,
) -> Result<(&'a [u8], Option<&'a str>), Halt> {
    let slot = &seat.target.slot;
    let refuse = |why: &str, err: &mut dyn Write| {
        writeln!(err, "Error: {why}. Nothing was stopped or reseated.")?;
        Err(Halt::End(Ended::Refused(CauseClass::Other)))
    };
    let Ok(locked) = snapshot else {
        return refuse("cannot read the seat record", err);
    };
    if crate::meta::sole_value(locked, &format!("seat.{slot}"))
        != Some(seat.target.agent.as_bytes())
    {
        return refuse("source changed", err);
    }
    let proven = match crate::meta::seat_move_launch(locked, slot) {
        Ok(launch) => launch,
        Err(why) => return refuse(why, err),
    };
    let direct = match crate::meta::raw_composed_seat(locked, slot) {
        Ok(word) => word,
        Err(why) => return refuse(&why, err),
    };
    if crate::meta::composed_held(locked, slot) {
        return refuse(
            "held seat: stop, restore authority and resume, or retire and spawn again",
            err,
        );
    }
    if direct.is_some() || seat.from.contains(':') || seat.to.contains(':') {
        if ask.parsed.route != Route::Manual || locked_source(locked, slot) != seat.from {
            return refuse("composed seat moved or automatic move requested", err);
        }
        let current = crate::meta::Meta::parse(&String::from_utf8_lossy(locked));
        let Some(row) = current
            .roster()
            .iter()
            .find(|row| row.slot == *slot && row.name == seat.target.agent)
        else {
            return refuse("source changed", err);
        };
        if seat.moving.origin != move_identity(locked, slot) {
            return refuse("seat identity changed", err);
        }
        if direct.is_some() {
            match source_command(&seat.dir, locked, row) {
                Ok(Some(command)) if seat.from_command.as_ref() == Some(&command) => {}
                Err(_) if seat.discard() => {}
                _ => return refuse("source authority changed", err),
            }
        }
        let Ok(next) = destination(
            &seat.dir,
            locked,
            ask.parsed,
            row,
            row.profile.as_deref().unwrap_or_default(),
        ) else {
            return refuse("destination is no longer admitted", err);
        };
        if next.canonical != seat.moving.canonical
            || next.command != seat.moving.command
            || next.pair != seat.moving.pair
            || next.account.as_ref().map(|a| (&a.row, &a.base))
                != seat.moving.account.as_ref().map(|a| (&a.row, &a.base))
        {
            return refuse("destination changed", err);
        }
    }
    Ok((locked, proven))
}

fn direct_source(
    bytes: &[u8],
    seated: &crate::meta::RosterEntry,
    parsed: &Parsed,
    err: &mut impl Write,
) -> Result<bool, Halt> {
    let refused = Halt::End(Ended::Refused(CauseClass::Other));
    let direct = match crate::meta::raw_composed_seat(bytes, &seated.slot) {
        Ok(word) => word,
        Err(why) => {
            writeln!(err, "Error: {why}")?;
            return Err(refused);
        }
    };
    if (direct.is_some() || parsed.profile.contains(':'))
        && (parsed.route != Route::Manual
            || !seated.slot.starts_with("spawned.")
            || crate::meta::composed_held(bytes, &seated.slot)
            || parsed.ended.borrow().choice.is_some())
    {
        writeln!(
            err,
            "Error: composed requests require a manual worker move without a conversation choice. For a held worker, stop, restore authority and resume, or retire and spawn again."
        )?;
        return Err(refused);
    }
    Ok(direct.is_some())
}

fn admitted_source(
    dir: &Path,
    bytes: &[u8],
    seated: &crate::meta::RosterEntry,
    parsed: &Parsed,
    caller: &Caller,
    direct: bool,
    err: &mut impl Write,
) -> Result<Option<String>, Halt> {
    let refused = Halt::End(Ended::Refused(CauseClass::Other));
    Ok(match source_command(dir, bytes, seated) {
        Ok(command) => command,
        Err(_)
            if direct
                && !parsed.implicit
                && !parsed.profile.contains(':')
                && parsed.tier.is_none()
                && parsed.stop != StopPolicy::Unknown
                && parsed.client.is_none()
                && caller.display.is_empty() =>
        {
            None
        }
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was reseated.")?;
            if direct {
                writeln!(
                    err,
                    "Only a human shell outside ae panes can replace a stopped harness in an idle stamped pane with an explicit ordinary profile and a fresh conversation. Omit @CLIENT, --fast, --no-fast, --conversation and --stop-unknown."
                )?;
            }
            return Err(refused);
        }
    })
}

/// Step 1 of the order: the session, the caller, the seat and the profile
/// resolve, and nothing is written. Every refusal here is
/// [`Ended::Refused`] for [`CauseClass::Other`]: nothing of the seat changed.
fn admit<'w>(
    ask: &Ask<'w>,
    caller: Result<Caller, String>,
    err: &mut impl Write,
) -> Result<Admitted<'w>, Halt> {
    let (parsed, refused) = (ask.parsed, Halt::End(Ended::Refused(CauseClass::Other)));
    // The seed is built from the world the caller already enumerated, so the
    // pack a successor is handed is the one `ae brief --seat` prints this
    // instant — and an incomplete enumeration refuses rather than packs a
    // session it only half saw.
    let Some(entry) = ask.world.and_then(|world| {
        world
            .sessions
            .iter()
            .find(|entry| entry.name == parsed.session)
    }) else {
        writeln!(
            err,
            "Error: no session named '{}' that ae could read.",
            parsed.session
        )?;
        return Err(refused);
    };
    let dir = crate::inventory::Roots::under(ask.root)
        .sessions()
        .join(&parsed.session);
    if choice::stopped(parsed, &dir) {
        let (is, then) = ("The session is stopped: run ae", "first, then the command.");
        writeln!(err, "{is} {} {then}", pasteable(&parsed.session))?;
        return Err(refused);
    }
    let caller = match caller {
        Ok(caller) => caller,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Err(refused);
        }
    };
    // THE ROSTER FIRST, and tmux only after it. Everything a typo gets wrong —
    // the seat's name, the profile — is a DURABLE fact, and answering it from
    // the meta means a stopped session diagnoses the argv exactly as a running
    // one does instead of refusing for want of a pane.
    let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let Some(seated) = meta.roster().iter().find(|row| row.name == parsed.agent) else {
        let roster: Vec<&str> = meta.roster().iter().map(|row| row.name.as_str()).collect();
        writeln!(
            err,
            "Error: '{}' has no seat named '{}'; its roster is {}.",
            parsed.session,
            parsed.agent,
            if roster.is_empty() {
                "empty".to_owned()
            } else {
                roster.join(", ")
            }
        )?;
        return Err(refused);
    };
    let recorded = seated.profile.clone().unwrap_or_default();
    // What the seat recorded BEFORE the move, for the two messages that must
    // say what a half-finished move left behind. A seat with no profile row is
    // legal input: the move is what gives it one, and an empty string never
    // equals the non-empty profile the parse guarantees.
    let was = if recorded.is_empty() {
        "no profile".to_owned()
    } else {
        format!("profile '{recorded}'")
    };
    let direct = direct_source(&bytes, seated, parsed, err)?;
    let mut moving = match destination(&dir, &bytes, parsed, seated, &recorded) {
        Ok(moving) => moving,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Err(refused);
        }
    };
    admission_block(&dir, &bytes, parsed, err)?;
    let from_command = admitted_source(&dir, &bytes, seated, parsed, &caller, direct, err)?;
    // The moment of a human's choice: say once if the seat has no exit off
    // the account it moves to — a `profile@client` move's own, not the
    // profile's default. The watchdog's own move is no choice of anyone's.
    if parsed.route != Route::Peer
        && moving.conflict.is_none()
        && caller.display != crate::watchdog::WATCHDOG_ACTOR
        && let Some(line) = cover_warning(
            &dir,
            &bytes,
            &parsed.profile,
            moving.pair.is_some().then_some(moving.command.as_str()),
        )
    {
        writeln!(err, "{line}")?;
    }
    let target = place(&dir, parsed, &caller, &seated.slot, err)?;

    let from = crate::meta::left_ref(&recorded, &seated.client);
    let to = if parsed.profile.contains(':') {
        parsed.profile.clone()
    } else {
        parsed.client.as_ref().map_or_else(
            || parsed.profile.clone(),
            |label| format!("{}@{label}", parsed.profile),
        )
    };
    if direct || parsed.profile.contains(':') {
        moving.origin = move_identity(&bytes, &seated.slot);
    }
    Ok(Admitted {
        entry,
        dir,
        caller,
        was,
        from,
        to,
        moving,
        from_command,
        target,
    })
}

/// Where the seat moves, resolved — or the refusal line, nothing stopped or
/// written: something must move ([`same_client`]), the profile (bare) or the
/// pair ([`resolve_pair`]) must resolve, and a move must not land on a client
/// row ae cannot read.
fn destination(
    dir: &Path,
    bytes: &[u8],
    parsed: &Parsed,
    seated: &crate::meta::RosterEntry,
    recorded: &str,
) -> Result<Moving, String> {
    // A tier-only move took its pair from an earlier read: a move that landed
    // since refuses, so this one never moves the seat back onto it.
    if parsed.implicit
        && (recorded != parsed.profile
            || !recorded.contains(':') && !same_client(parsed.client.as_deref(), &seated.client))
    {
        return Err(format!(
            "Error: '{}' moved while this reseat read it — nothing was stopped or reseated. Run \
             the command again.",
            parsed.agent
        ));
    }
    // A damaged tier row refuses before anything is stopped: the seat's own
    // start, and the dead proof after a stop, would refuse it later.
    let recorded_tier = crate::meta::raw_seat_tier(bytes, &seated.slot)
        .map_err(|why| format!("Error: seat {}: {why} Nothing was reseated.", seated.slot))?;
    let slim_moves = crate::meta::raw_seat_slim(bytes, &seated.slot)
        .map_err(|why| format!("Error: seat {}: {why}. Nothing was reseated.", seated.slot))?
        .is_some()
        && parsed.no_slim;
    // A tier the seat does not already record is a move of its own: the same
    // profile on the same account, restarted with the new tier.
    let tier_moves = parsed
        .tier
        .is_some_and(|(tier, _)| recorded_tier != Some(tier));
    let resolve = || match parsed.client.as_deref() {
        _ if parsed.profile.contains(':') => direct_move(bytes, parsed),
        None => resolve_profile(dir, bytes, &parsed.profile, &parsed.agent)
            .map_err(|why| format!("Error: {why}. Nothing was reseated.")),
        Some(label) => {
            let fresh =
                !parsed.implicit && !matches!(parsed.route, Route::Automatic | Route::Requested);
            resolve_pair(
                fresh.then_some(dir),
                bytes,
                &parsed.profile,
                label,
                &parsed.agent,
            )
        }
    };
    // Before anything is stopped, and before "already runs": a tier on a
    // client without a tier switch is refused, never dropped and never passed
    // on, even when the seat already records that tier dormant.
    let tiered = match parsed.tier {
        Some((_, flag)) => {
            let moving = resolve()?;
            if let Some(why) = crate::spawn::tier_tool_refusal(flag, &parsed.profile, moving.tool) {
                return Err(format!("{why} Nothing was reseated."));
            }
            Some(moving)
        }
        None => None,
    };
    if recorded == parsed.profile
        && (recorded.contains(':') || same_client(parsed.client.as_deref(), &seated.client))
        && !tier_moves
        && !slim_moves
        && parsed.ended.borrow().choice.is_none()
    {
        return Err(match parsed.client.as_deref() {
            None => format!(
                "Error: '{}' already runs profile '{}' — there is nothing to move. `relaunch {}` \
                 brings it back on the same profile.",
                parsed.agent, parsed.profile, parsed.agent
            ),
            Some(label) => format!(
                "Error: '{}' already runs profile '{}' on client '{label}' — there is nothing to \
                 move. `relaunch {}` brings it back on the same profile.",
                parsed.agent, parsed.profile, parsed.agent
            ),
        });
    }
    let moving = match tiered {
        Some(moving) => moving,
        None => resolve()?,
    };
    slim_guard(bytes, &seated.slot, parsed, &moving).map_err(|why| {
        format!(
            "Error: {}. Nothing was reseated.",
            why.trim_end_matches('.')
        )
    })?;
    // A move onto a seat whose client row ae cannot read is refused HERE,
    // before anything is stopped, with the words the seat's own read uses: a
    // move must not stop a tool to then publish over a record it never read.
    if seated.client == crate::meta::RecordedClient::Invalid {
        return Err(format!(
            "Error: {}. Nothing was reseated.",
            crate::run::unusable_client(&seated.slot)
        ));
    }
    Ok(moving)
}

/// The seat's PANE, resolved after every durable fact: the target, never the
/// caller's own pane, and stamped with the slot the roster seats it at.
fn place(
    dir: &Path,
    parsed: &Parsed,
    caller: &Caller,
    slot: &str,
    err: &mut impl Write,
) -> Result<Target, Halt> {
    let refused = Halt::End(Ended::Refused(CauseClass::Other));
    let target = match resolve(dir, &parsed.agent, &parsed.session) {
        Ok(target) => target,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Err(refused);
        }
    };
    // NOT YOUR OWN SEAT. The dead proof would refuse a live caller anyway, so
    // this closes no hole today — it states the rule instead of leaving it to
    // an accident of ordering, and it says the useful thing: the seat running
    // this command cannot be the seat whose tool is replaced under it.
    if caller.pane.as_deref() == Some(target.pane.as_str()) {
        writeln!(
            err,
            "Error: '{}' is THIS pane — a seat cannot reseat itself, because the tool running the \
             command is the one that would be replaced. Ask another seat, or run it from a shell.",
            target.agent
        )?;
        return Err(refused);
    }
    // The pane's own stamp against the roster. They disagree only when a stamp
    // is stale or a meta was hand-edited, and the move would then be published
    // for one seat and pasted into another's pane.
    if target.slot != slot {
        writeln!(
            err,
            "Error: pane {} is stamped slot {} but '{}' seats '{}' at {slot} — fix the meta, or \
             stop and resume the session.",
            target.pane, target.slot, parsed.session, parsed.agent
        )?;
        return Err(refused);
    }
    Ok(target)
}

/// The orchestrator's move of another session's seat ([`Route::Dispatched`]),
/// under the target's lifecycle lock and before anything is copied or stopped,
/// judged on the EXACT destination the move runs (`seat.moving`) and the keep
/// and carry evidence it consumes: the seat's recorded binary on the same
/// portable adapter, and a conversation that travels ([`travels`]) the way that
/// evidence says — a keep the keep rule takes, or a carry whose Check ran.
/// Admitted, it mints the successor launch and returns it: the move is strict
/// past the stop ([`Prepared::strict`]), and its strict resume record is
/// staged at the stop's last word ([`move_seat`]), never before the frame is
/// proven. Every other route answers `None` untouched.
fn dispatched_gate(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    (keeping, checked): (bool, bool),
    err: &mut impl Write,
) -> Result<Option<String>, Halt> {
    if ask.parsed.route != Route::Dispatched {
        return Ok(None);
    }
    let (slot, moving) = (&seat.target.slot, &seat.moving);
    let recorded = crate::lifecycle::meta_value(locked, &format!("agent_bin.{slot}"));
    let why = if recorded.is_empty() || moving.binary != recorded {
        Some(format!(
            "it runs binary '{}', not the seat's recorded '{recorded}'",
            moving.binary
        ))
    } else if ToolKind::from_binary_name(&recorded) != moving.tool
        || moving.tool.adapter().carry == crate::tool::CarrySpec::NotPortable
    {
        Some(format!(
            "the adapter of '{recorded}' does not carry a conversation as portable files"
        ))
    } else {
        match travels(&seat.dir, locked, slot, &seat.to) {
            Ok(Travels::Kept) if keeping => None,
            Ok(Travels::Carried) if checked => None,
            Ok(_) => Some("the move it runs does not prove it".to_owned()),
            Err(why) => Some(why),
        }
    };
    if let Some(why) = why {
        writeln!(
            err,
            "Error: the orchestrator seat moves a seat of another session only where its \
             conversation travels, and '{}' cannot ({why}). Nothing was stopped or reseated.",
            seat.to
        )?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    Ok(Some(crate::session_launch::launch_token(moving.tool, None)))
}

/// What the records under the lock answered before anything is stopped.
struct Prepared {
    taken: bool,
    /// The conversation id the seat records, `harness_session.<slot>`.
    prior: String,
    /// An automatic move of an orchestrator's seat: the chat admission it
    /// holds and the travel it proved ([`orchestrator_guard`]).
    guard: Option<OrchestratorGuard>,
    /// The launch minted by [`choice::prepare`] for a named conversation or
    /// by [`dispatched_gate`]. Both require a strict resume record at the stop.
    successor: Option<String>,
    /// Whether the move KEEPS that conversation ([`keeps`]).
    keeping: bool,
    /// What the carry Check proved, kept for the copy: `None` when no carry
    /// was asked of it.
    checked: Option<crate::carry::Crossing>,
    /// The conversation a person named, which `prior` then holds.
    choice: Option<choice::Chosen>,
}

impl Prepared {
    /// The move never lands on a fresh conversation past the stop: an
    /// orchestrator's guarded move, or the orchestrator's move of another
    /// session's seat. A failed copy or a lost keep then sends the seat back
    /// on its old profile ([`hold_back`]), and `_run` resumes exactly or not at
    /// all under the strict resume record staged before the stop.
    const fn strict(&self) -> bool {
        self.guard.is_some() || self.successor.is_some()
    }
}

/// Tier and --no-slim moves recheck the source under the lock before a stop.
/// Both read the source, and an implicit move its whole destination,
/// from the record before the lock: a move that landed since refuses, so this
/// one never moves the seat back onto a stale profile or account. And a
/// TIER-ONLY MOVE never changes accounts: a config edit that makes the
/// recorded profile or client select another store refuses instead of
/// carrying or seeding the seat away ([`same_account`] over `locked`).
fn tier_guard(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<(), Halt> {
    if (ask.parsed.tier.is_some() || ask.parsed.no_slim)
        && locked_source(locked, &seat.target.slot) != seat.from
    {
        writeln!(
            err,
            "Error: '{}' moved while this reseat waited for the lock (it no longer runs {}) — \
             nothing was stopped or reseated. Run the command again.",
            ask.parsed.agent, seat.from
        )?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    if let Some((tier, _)) = ask.parsed.tier
        && let Some(why) = locked_tier_refusal(
            locked,
            &seat.target.slot,
            tier,
            seat.from == seat.to,
            &ask.parsed.agent,
        )
    {
        writeln!(err, "{why}")?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    let row =
        |key: &str| crate::lifecycle::meta_value(locked, &format!("{key}.{}", seat.target.slot));
    let to = (seat.moving.account.as_ref())
        .map(|account| (account.row.as_str(), account.base.as_deref()));
    if !ask.parsed.implicit || same_account(&row("config_home"), &row("config_home_base"), to) {
        return Ok(());
    }
    writeln!(
        err,
        "Error: '{}' would run '{}' on another account than the one it records — a reseat \
         without --using keeps it, so nothing was stopped or reseated. Name the destination with \
         --using to move accounts.",
        seat.target.agent, seat.from
    )?;
    Err(Halt::End(Ended::Refused(CauseClass::Other)))
}

/// PURE: the lock-time answer to a tier move, from the `locked` record, which
/// replaces the admission-time read: a damaged row refuses, and a same-pair
/// move onto the tier the seat already records refuses, because a reseat that
/// landed while this one waited already did the move. A move to another
/// tier, or onto another pair, runs in lock order.
fn locked_tier_refusal(
    locked: &[u8],
    slot: &str,
    requested: crate::meta::Tier,
    same_pair: bool,
    agent: &str,
) -> Option<String> {
    match crate::meta::raw_seat_tier(locked, slot) {
        Err(why) => Some(format!("Error: seat {slot}: {why} Nothing was reseated.")),
        Ok(Some(recorded)) if same_pair && recorded == requested => Some(format!(
            "Error: '{agent}' already runs at the {} tier — a reseat landed while this one \
             waited for the lock, so nothing was stopped or reseated.",
            requested.word()
        )),
        Ok(_) => None,
    }
}

/// PURE: the profile, `@client` when the seat records a usable label, that
/// the seat in `slot` runs per the `locked` record: the spelling
/// [`Admitted::from`] uses, so the two compare.
fn locked_source(locked: &[u8], slot: &str) -> String {
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(locked));
    meta.roster()
        .iter()
        .find(|row| row.slot == slot)
        .map(|row| crate::meta::left_ref(row.profile.as_deref().unwrap_or_default(), &row.client))
        .unwrap_or_default()
}

fn slim_destination(
    bytes: &[u8],
    slot: &str,
    form: &crate::meta::SlimSeat,
    moving: &Moving,
    route: Route,
) -> Result<(), String> {
    let command =
        crate::launch_cmd::lex_simple_command(&moving.command).map_err(|why| why.to_string())?;
    let home = moving.account.as_ref().map(|a| a.path.as_path());
    let (cwd, _) = crate::meta::effective_seat_dir(bytes, slot)?;
    if route.automatic_policy() || (form.mcp.is_empty() && form.skill.is_empty()) {
        return crate::run::slim::check_destination(&command, form, home, Path::new(&cwd));
    }
    crate::run::slim::admit(
        &command,
        form,
        moving.account.as_ref(),
        Path::new(&cwd),
        crate::run::slim::account_path(&moving.base),
        " Or use --no-slim. The worker then starts in its normal form.",
    )
}

fn slim_guard(bytes: &[u8], slot: &str, parsed: &Parsed, moving: &Moving) -> Result<(), String> {
    let slim = crate::meta::raw_seat_slim(bytes, slot)?;
    if slim.is_none() && parsed.no_slim && parsed.implicit && parsed.tier.is_none() {
        return Err(format!("{} already runs without --slim", parsed.agent));
    }
    if let Some(form) = slim.filter(|_| !parsed.no_slim) {
        if parsed.profile.contains(':') {
            return Err("A composed profile needs --no-slim.".to_owned());
        }
        slim_destination(bytes, slot, &form, moving, parsed.route)?;
        crate::run::slim::rules()?;
    }
    Ok(())
}

/// A REQUESTED move's own checks, first under the lifecycle lock: its binding
/// (a relaunch, an owner's reseat or an automatic move since the request
/// minted another launch, and the request has no authority over that
/// incarnation), then its adapter rule against the profile as it resolves now
/// and the binary the seat records now. Any other move passes.
fn requested_guard(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<(), Halt> {
    if let Some(why) = ask
        .parsed
        .bound
        .as_ref()
        .and_then(|bound| bound.changed(locked))
    {
        writeln!(
            err,
            "Error: stale request: {why} — nothing was stopped or reseated."
        )?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    if let Err(why) = slim_guard(locked, &seat.target.slot, ask.parsed, &seat.moving) {
        writeln!(
            err,
            "Error: {}. Nothing was stopped or reseated.",
            why.trim_end_matches('.')
        )?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    tier_guard(ask, seat, locked, err)?;
    if ask.parsed.route == Route::Requested {
        let to = ask.parsed.client.as_deref().map_or_else(
            || ask.parsed.profile.clone(),
            |label| format!("{}@{label}", ask.parsed.profile),
        );
        if let Err(why) = portable_same_adapter(&seat.dir, locked, &seat.target.slot, &to) {
            writeln!(err, "Error: {why} — nothing was stopped or reseated.")?;
            return Err(Halt::End(Ended::Refused(CauseClass::Other)));
        }
    }
    Ok(())
}

/// Under the lock and before the stop: the automatic gate, the keep question,
/// the carry Check and the tool-change note — reads and stderr only.
/// A destination whose scope its vendor refused is refused at admission,
/// before anything is stopped: the move would only stop a working seat to
/// start one on an account the vendor will not serve. The same hold as the
/// lock-time recheck ([`blocked_guard`]), so a block that beat the admission
/// spends no attempt either.
fn admission_block(
    dir: &Path,
    bytes: &[u8],
    parsed: &Parsed,
    err: &mut impl Write,
) -> Result<(), Halt> {
    let Some(record) = scope_blocked(
        dir,
        bytes,
        &parsed.profile,
        parsed.client.as_deref(),
        crate::time::Timestamp::now().epoch(),
    ) else {
        return Ok(());
    };
    writeln!(err, "Error: {}. Nothing was reseated.", record.refusal())?;
    Err(Halt::End(Ended::Refused(CauseClass::ScopeBlocked)))
}

/// THE VENDOR BLOCK, read again under the lock and before anything is
/// checked, copied or stopped: a block booked since the destination was chosen
/// holds the move, and the next round's chooser skips it. The clock is read
/// HERE, under the lock: the request's own instant predates the wait, and a
/// block stamped during it would read as a future stamp, which is no block.
fn blocked_guard(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<(), Halt> {
    if let Some(record) = scope_blocked(
        &seat.dir,
        locked,
        &ask.parsed.profile,
        ask.parsed.client.as_deref(),
        crate::time::Timestamp::now().epoch(),
    ) {
        writeln!(err, "Error: {}. Nothing was reseated.", record.refusal())?;
        return Err(Halt::End(Ended::Refused(CauseClass::ScopeBlocked)));
    }
    Ok(())
}

/// THE SEAT'S OWN LOGIN, an automatic move's last word before the stop: the
/// watchdog books a suspected expiry only under this same lock, so what the
/// journal says here stays true until the move is published.
fn login_gate(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    target: &Target,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<(), Halt> {
    let of = (
        ask.parsed.session.as_str(),
        target.slot.as_str(),
        target.agent.as_str(),
    );
    match crate::autoreseat::login_stands(&seat.dir, locked, of) {
        Ok(false) => Ok(()),
        Ok(true) => {
            writeln!(
                err,
                "Error: the seat's login is suspected expired (provisional)"
            )?;
            Err(Halt::End(Ended::Refused(CauseClass::LoginSuspected)))
        }
        Err(why) => {
            writeln!(err, "Error: {why}, so the seat's login cannot be judged")?;
            Err(Halt::End(Ended::Refused(CauseClass::Lock)))
        }
    }
}

fn prepare(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<Prepared, Halt> {
    let (target, moving) = (&seat.target, &seat.moving);
    requested_guard(ask, seat, locked, err)?;
    blocked_guard(ask, seat, locked, err)?;
    if let Some(prepared) = choice::prepare(ask, seat, locked, err)? {
        return Ok(prepared);
    }
    // THE ONE AUTOMATIC GATE, under the lock and before anything is checked,
    // copied or stopped: the persisted record at this read decides. A later
    // observation written under the meta lock alone is not seen (named residual).
    if ask.parsed.route.automatic_policy()
        && let Some(hold) = crate::run::observed_standing(&seat.dir, &target.slot)
    {
        writeln!(err, "Error: {}", crate::autoreseat::observed_summary(&hold))?;
        return Err(Halt::End(Ended::Refused(CauseClass::ObservedChoice)));
    }
    // THE PAIR, read again under the same lock (#305): every automatic move of
    // either half takes it, so the partner's row here is the one its own last
    // move committed. A destination that would collapse the pair holds.
    if ask.parsed.route.automatic_policy()
        && let Some(why) =
            crate::autoreseat::leg::pair_changed(&seat.dir, locked, &target.slot, &moving.command)
    {
        writeln!(err, "Error: {why}")?;
        return Err(Halt::End(Ended::Refused(CauseClass::PairChanged)));
    }
    // A RETURN, read again under the same lock (#305): a human's or an agent's
    // reseat since the return was chosen is a choice, and wins.
    if let Some(AutomaticMove::Return(expect)) = &ask.parsed.expect
        && let Some(why) = crate::autoreseat::leg::return_changed(
            &seat.dir,
            locked,
            (&ask.parsed.session, &target.slot, &target.agent),
            expect,
        )
    {
        writeln!(err, "Error: {why}")?;
        return Err(Halt::End(Ended::Refused(CauseClass::ReturnChanged)));
    }
    // THE LEAD FLOOR, read again under the same lock (#309): the global config and
    // the destination as they stand now, so a floor raised or a profile re-pinned
    // after the choice cannot carry a lead past it. A manual reseat never asks.
    if ask.parsed.route.automatic_policy() {
        let global = crate::autoreseat::settings(Some(&crate::doors::config_file(
            crate::shape::current(),
            ask.root,
        )));
        let destination = crate::autoreseat::Model {
            pin: moving.pin.clone(),
            tool: Some(moving.tool),
        };
        // The SOURCE is read from the locked bytes too: `seat.from_command` was
        // read before the lock, and a reseat that won the lock in between would
        // leave it naming the model the seat no longer runs. A row or command
        // ae cannot read now is no model, so nothing is exempt by it.
        let source = crate::meta::Meta::parse(&String::from_utf8_lossy(locked))
            .roster()
            .iter()
            .find(|row| row.slot == target.slot && row.name == target.agent)
            .and_then(|row| recorded_command(&seat.dir, locked, row));
        // The destination as the chain spells it (`seat.to`): a return to a
        // root that carried a client is exempt as that pair, never as its
        // bare profile.
        if let Some(why) = crate::autoreseat::leg::floor_changed(
            &global,
            (&seat.dir, locked),
            (&ask.parsed.session, &target.slot, &target.agent),
            (source.as_deref(), &seat.to, &destination),
            matches!(ask.parsed.expect, Some(AutomaticMove::Return(_))),
        ) {
            writeln!(err, "Error: {why}")?;
            return Err(Halt::End(Ended::Refused(CauseClass::FloorChanged)));
        }
        // THE ORCHESTRATOR'S RULES, read again under the same lock: a switch
        // flipped away from `all`, a policy flipped to `off`, or a model that is
        // no longer the running one, since the choice cannot carry the
        // orchestrator past `auto_reseat_orchestrator`. Only its pane is read.
        let fresh = crate::autoreseat::leg::is_orchestrator_main(locked, &target.slot)
            .then(|| crate::transport::capture_pane(&target.server, &target.pane))
            .flatten();
        if let Some(why) = crate::autoreseat::leg::orchestrator_changed(
            &global,
            locked,
            (&ask.parsed.session, &target.slot, &target.agent),
            &destination,
            fresh.as_deref(),
        ) {
            writeln!(err, "Error: {why}")?;
            return Err(Halt::End(Ended::Refused(CauseClass::OrchestratorChanged)));
        }
        let login = (seat.to.as_str(), moving.tool, moving.account.as_ref());
        if crate::autoreseat::leg::orchestrator_login_changed(&global, locked, &target.slot, login)
        {
            let why = "ae cannot prove account_copy consent. Nothing was stopped.";
            writeln!(err, "Error: {why}")?;
            return Err(Halt::End(Ended::Refused(CauseClass::OrchestratorChanged)));
        }
        login_gate(ask, seat, target, locked, err)?;
    }
    let prior = crate::lifecycle::meta_value(locked, &format!("harness_session.{}", target.slot));
    // DOES THE SEAT KEEP ITS CONVERSATION? From the records under the lock.
    let taken = crate::conversation::holder(&seat.dir, &target.slot, &prior);
    if let Some(who) = &taken {
        writeln!(err, "ae: {who} records {prior}.")?;
    }
    let keeping = !seat.discard() && taken.is_none() && locked_keeps(ask, seat, locked, &prior);
    // A CARRY THAT WOULD FAIL refuses HERE, before a running tool is ended: the
    // whole copy set is proven by the copy's own walk, writing nothing. A
    // working copy ae cannot use is left to the stop and the dead proof, which
    // name it in their own words.
    // What it proved is KEPT: the copy after the stop archives exactly what
    // this Check decided, or nothing.
    let checked = if seat.discard() || taken.is_some() {
        None
    } else {
        carry_check(locked, target, moving, &prior, err)?
    };
    // THE ORCHESTRATOR, read again under the same lock: the move holds
    // chat admission until the new tool has started, checks the journal
    // and goes on only where its conversation travels.
    let guard = orchestrator_gate(ask, seat, locked, (&prior, keeping, checked.is_some()), err)?;
    // THE ORCHESTRATOR'S MOVE OF ANOTHER SESSION'S SEAT, read under the same
    // lock: the exact destination this move runs keeps or carries the
    // conversation, so past the stop it never lands on a fresh one.
    let successor = dispatched_gate(ask, seat, locked, (keeping, checked.is_some()), err)?;
    change_note(ask, seat, locked, &prior, err)?;
    Ok(Prepared {
        taken: seat.discard() || taken.is_some(),
        prior,
        guard,
        successor,
        keeping,
        checked,
        choice: None,
    })
}

fn change_note(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    prior: &str,
    err: &mut impl Write,
) -> Result<(), Halt> {
    let (target, moving) = (&seat.target, &seat.moving);
    // A TOOL CHANGE says what it costs before anything happens, a dead pane
    // included ([`tool_change_note`]).
    let from_binary = crate::lifecycle::meta_value(locked, &format!("agent_bin.{}", target.slot));
    if let Some(note) = tool_change_note(
        &target.agent,
        &ask.parsed.profile,
        &from_binary,
        &moving.binary,
        prior,
    ) {
        writeln!(err, "{note}")?;
    }
    Ok(())
}

/// DOES THE SEAT KEEP ITS CONVERSATION? [`keeps`] over the records read
/// under the lock (`locked`), for [`prepare`]. A kept move stays in its
/// account, which a carry never does.
fn locked_keeps(ask: &Ask<'_>, seat: &Admitted<'_>, locked: &[u8], prior: &str) -> bool {
    let moving = &seat.moving;
    let row =
        |key: &str| crate::lifecycle::meta_value(locked, &format!("{key}.{}", seat.target.slot));
    keeps(&Keep {
        from_binary: &row("agent_bin"),
        to_binary: &moving.binary,
        tool: moving.tool,
        id: prior,
        from_home: &row("config_home"),
        from_base: &row("config_home_base"),
        to_home: (moving.account.as_ref())
            .map(|account| (account.row.as_str(), account.base.as_deref())),
        from_command: seat.from_command.as_deref(),
        to_command: &moving.command,
        same_seat_tier: (ask.parsed.tier.is_some() || ask.parsed.no_slim) && seat.from == seat.to,
    })
}

/// The carry [`prepare`] proves before a running tool is ended: the copy's own
/// walk in Check mode, writing nothing. `None` when no carry applies; a carry
/// that would fail refuses here, with nothing stopped.
fn carry_check(
    locked: &[u8],
    target: &Target,
    moving: &Moving,
    prior: &str,
    err: &mut impl Write,
) -> Result<Option<crate::carry::Crossing>, Halt> {
    if let Ok(work_dir) = crate::seat_relaunch::seat_work_dir(locked, &target.slot)
        && let Some(plan) = carry_plan(locked, &target.slot, moving, prior, &work_dir)
    {
        match crate::carry::run(&plan, crate::carry::Mode::Check) {
            Ok(crossing) => return Ok(Some(crossing)),
            Err(why) => {
                let (from, to) = plan.homes();
                writeln!(
                    err,
                    "Error: '{}' could not carry conversation {} from {} to {} ({why}) — nothing \
                     was stopped or reseated.",
                    target.agent,
                    plan.id(),
                    from.display(),
                    to.display()
                )?;
                return Err(Halt::End(Ended::Refused(carry_class(why.kind()))));
            }
        }
    }
    Ok(None)
}

/// The orchestrator's gate ([`orchestrator_guard`]), then its travel proven
/// again by the same reads that decide the move itself — a keep the keep rule
/// takes, or a carry whose Check ran — and its strict resume record staged
/// ([`stage_guard`]). Before the stop: every refusal stops nothing. Any other
/// seat, or a [`Route::Manual`] move, has no gate.
fn orchestrator_gate(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    (prior, keeping, checked): (&str, bool, bool),
    err: &mut impl Write,
) -> Result<Option<OrchestratorGuard>, Halt> {
    if ask.parsed.route == Route::Peer && !crate::meta::is_seat(locked, ask.root) {
        writeln!(err, "{NO_STANDING_LIMIT}")?;
        return Err(Halt::End(Ended::Refused(CauseClass::Other)));
    }
    if !ask.parsed.route.orchestrator_guarded()
        || crate::meta::meta_agent_role(locked) != crate::meta::MetaAgentRole::Role
    {
        return Ok(None);
    }
    let guard = orchestrator_guard(ask, seat, locked, err)?;
    let agrees = match guard.travel {
        Travels::Kept => keeping,
        Travels::Carried => checked,
    };
    if !agrees {
        writeln!(
            err,
            "Error: {} (the move to '{}' does not prove it) — nothing was stopped or reseated.",
            crate::autoreseat::leg::NO_KEEPER,
            seat.to
        )?;
        return Err(Halt::End(Ended::Refused(CauseClass::NoCandidate)));
    }
    if ask.parsed.route != Route::Peer {
        stage_guard(seat, locked, (prior, &guard.successor), err)?;
    }
    Ok(Some(guard))
}

/// What an automatic move of an orchestrator's seat holds from its gate until
/// the new tool has started.
struct OrchestratorGuard {
    /// The session chat's admission lock: no owner send, and no relay of the
    /// seat (which takes the same lock from its claim to its result), can
    /// start while it is held. Released with the lifecycle lock.
    _admission: std::fs::File,
    /// How the conversation travels ([`travels`]).
    travel: Travels,
    /// The successor's launch id, minted here and published by the meta move,
    /// already named by the strict resume record ([`stage_guard`]).
    successor: String,
}

/// THE ORCHESTRATOR'S GATE, under the lifecycle lock and before the stop: the
/// chat's admission without waiting, its journal ([`Route::journal_hold`]), and a destination on
/// which the conversation travels ([`travels`]). Every refusal stops nothing.
fn orchestrator_guard(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<OrchestratorGuard, Halt> {
    let target = &seat.target;
    let route = ask.parsed.route;
    let identity = (
        ask.parsed.session.as_str(),
        target.slot.as_str(),
        target.agent.as_str(),
    );
    let admission = match crate::autoreseat::leg::move_admission(
        &seat.dir,
        identity,
        route.automatic_policy().then_some(ask.now.epoch()),
    ) {
        Ok(admission) => admission,
        Err(what) => {
            writeln!(err, "Error: {what} — nothing was stopped or reseated.")?;
            return Err(Halt::End(Ended::Refused(CauseClass::Busy)));
        }
    };
    if let Some(what) = route.journal_hold(&seat.dir, identity) {
        writeln!(err, "Error: {what} — nothing was stopped or reseated.")?;
        return Err(Halt::End(Ended::Refused(CauseClass::Busy)));
    }
    match travels(&seat.dir, locked, &target.slot, &seat.to) {
        Ok(travel) => Ok(OrchestratorGuard {
            _admission: admission,
            travel,
            successor: crate::session_launch::launch_token(seat.moving.tool, None),
        }),
        Err(why) => {
            writeln!(
                err,
                "Error: {} ({why}) — nothing was stopped or reseated.",
                crate::autoreseat::leg::NO_KEEPER
            )?;
            Err(Halt::End(Ended::Refused(CauseClass::NoCandidate)))
        }
    }
}

enum PriorPane {
    Resolved(Box<Proven>),
    Discarded(String),
}
impl PriorPane {
    fn travel(
        self,
        seat: &Admitted<'_>,
        locked: &[u8],
        prepared: &Prepared,
        broke: Ended,
        out: &mut impl Write,
        err: &mut impl Write,
    ) -> Result<(String, Travel), Halt> {
        Ok(match self {
            PriorPane::Resolved(before) => {
                let travel = conversation(seat, locked, prepared, &before, broke, out, err)?;
                (before.work_dir, travel)
            }
            PriorPane::Discarded(work_dir) => (
                work_dir,
                Travel {
                    carried: Carried::No,
                    planned: false,
                    keep_on: false,
                    marker: crate::run::started_marker(&seat.dir, &seat.target.slot),
                },
            ),
        })
    }
}

/// THE STOP, before the dead proof and before the launch files are cleared or
/// the meta moves (an orchestrator's strict resume record is already staged),
/// then the dead proof itself. Returns the proof with how every later refusal
/// ends ([`past_the_stop`]), decided HERE from whether this move stopped the
/// tool.
fn stop_and_prove_dead(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    at: &Record<'_>,
    hook: &mut dyn FnMut() -> bool,
    err: &mut impl Write,
    progress: &mut SeatWait<'_>,
) -> Result<(PriorPane, Ended), Halt> {
    let (dir, target) = (&seat.dir, &seat.target);
    if seat.discard() {
        let Some((_, work_dir, _)) =
            crate::seat_relaunch::prove_idle(dir, target, RESEAT_VERB, err)?
        else {
            return Err(Halt::End(Ended::Refused(CauseClass::Other)));
        };
        if !hook() {
            return Err(Halt::End(Ended::Refused(CauseClass::Other)));
        }
        ask.parsed.ended.borrow_mut().left = Some(false);
        return Ok((PriorPane::Discarded(work_dir), past_the_stop(false)));
    }
    let stop = stop_running_tool(
        dir,
        target,
        locked,
        ask.parsed,
        &mut *hook,
        err,
        Some(progress),
    )?;
    let stopped = match stop {
        Stop::Refused(class) => return Err(Halt::End(Ended::Refused(class))),
        Stop::NotRespawned | Stop::Failed => return Err(Halt::End(Ended::Failed)),
        // The record goes in only once the pane is PROVEN back at its shell:
        // an audit line claiming a stop that did not finish would outlive
        // every refusal above it.
        Stop::Stopped(binary) => {
            record(
                dir,
                at,
                target,
                &format!("stopped {binary} in place (pane {})", target.pane),
                Mentions::NothingOfIt,
            );
            true
        }
        // Nothing to stop, so the stop gave the caller no last word: this is it.
        Stop::NotRunning if !hook() => return Err(Halt::End(Ended::Refused(CauseClass::Other))),
        Stop::NotRunning => false,
    };
    let broke = past_the_stop(stopped);
    ask.parsed.ended.borrow_mut().left = Some(stopped);
    let Some(before) = crate::seat_relaunch::prove_dead(dir, target, RESEAT_VERB, err)? else {
        if ask.parsed.ended.borrow().choice.is_none()
            && let Some(line) = stopped_unmoved(stopped, &seat.entry.name, target, &seat.from)
        {
            writeln!(err, "{line}")?;
        }
        return Err(Halt::End(broke));
    };
    Ok((PriorPane::Resolved(Box::new(before)), broke))
}

/// PURE: the line a move owes when its stop ran and the dead proof then
/// refused. The tool is gone from the pane, and nothing was published, so
/// the seat still records `from` and a relaunch starts it where it stood. A
/// seat that was already dead was not touched: its refusal says enough.
fn stopped_unmoved(stopped: bool, session: &str, target: &Target, from: &str) -> Option<String> {
    stopped.then(|| {
        format!(
            "'{agent}' was stopped in place (pane {pane}) and still records '{from}': nothing \
             was moved. Repair what the line above names (for a labeled seat, the session's \
             global [clients] row or the recorded store), then run: ae @{session} relaunch {agent}",
            agent = target.agent,
            pane = target.pane,
        )
    })
}

/// What became of the conversation, past the dead proof.
struct Travel {
    carried: Carried,
    /// A carry was planned or a keep proven: the one path where ae has just
    /// PROVEN the start marker was there. Its own fact, never derived from
    /// [`Carried::travelled`]: a failed copy is Seeded and still planned.
    planned: bool,
    /// The keep probe found the conversation in its store.
    keep_on: bool,
    /// The slot's start marker, which `_run` reads to resume.
    marker: PathBuf,
}

/// PURE: what a move says when it cannot keep `prior`. A choice says nothing
/// here: it starts the named conversation or none, never a fresh one.
fn unkept_line(chosen: bool, prior: &str, why: &str) -> Option<String> {
    (!chosen).then(|| {
        format!(
            "could not keep conversation {prior} ({why}) — moving it on a fresh conversation \
             with its seed pack instead"
        )
    })
}

/// DOES THE CONVERSATION TRAVEL? The keep probe and what it says, the marker
/// proven writable, then the copy and what it says — in that order.
fn conversation(
    seat: &Admitted<'_>,
    locked: &[u8],
    prepared: &Prepared,
    before: &Proven,
    broke: Ended,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<Travel, Halt> {
    let (dir, target, moving, prior) = (&seat.dir, &seat.target, &seat.moving, &prepared.prior);
    // Asked here, past the dead proof and before anything is removed, so a
    // refusal costs only the reading. Every arm that does not carry leaves the
    // rest of the move exactly as it was.
    let plan = match &prepared.choice {
        Some(choice) if !choice.unmoved() => {
            writeln!(err, "Error: the file of conversation {prior} changed.")?;
            return Err(Halt::End(broke));
        }
        Some(choice) => choice.plan(moving, &before.work_dir),
        None if prepared.taken => None,
        None => carry_plan(locked, &target.slot, moving, prior, &before.work_dir),
    };
    // A conversation to keep must still be in the tool's own store, asked by
    // the probe `_run` resumes with, keyed by the seat's recorded working copy.
    // When it is not, the move seeds and says what it could not keep.
    let kept = match moving.account.as_ref() {
        Some(account) if prepared.keeping => Some(
            if crate::run::resumable_in(
                moving.tool,
                prior,
                &crate::launch_cmd::Resolved::Path(account.path.clone()),
                Some(Path::new(&before.work_dir)),
            ) {
                Carried::Kept
            } else {
                let why = format!("not in its store at {}", account.path.display());
                if let Some(line) = unkept_line(prepared.choice.is_some(), prior, &why) {
                    writeln!(out, "{line}")?;
                }
                Carried::Seeded(why)
            },
        ),
        _ => None,
    };
    let keep_on = kept == Some(Carried::Kept);
    let marker = crate::run::started_marker(dir, &target.slot);
    // THE RESUME MARKER, PROVEN WRITABLE BEFORE ANYTHING MOVES. `clear_slot`
    // below removes it and a carried seat has to have it back, or `_run` would
    // open a NEW conversation beside the store this is about to copy. The two
    // files cannot be one write, so the failure is taken HERE instead: nothing
    // has been removed, nothing copied, and the seat is exactly what it was.
    // Past this point the removal and the rewrite are two writes, and what can
    // separate them is a crash OR a rewrite that fails after the removal: the
    // clear arm below and the put-back arm both take that case, and both say
    // what they left. Re-running the same reseat converges — the source store
    // is untouched and the seat still records the conversation.
    if (plan.is_some() || keep_on)
        && let Err(why) = crate::launch::publish_data(&marker, b"")
    {
        writeln!(
            err,
            "Error: {why} — nothing was reseated and '{}' still records {}.",
            target.agent, seat.was
        )?;
        return Err(Halt::End(broke));
    }
    let planned = plan.is_some() || keep_on;
    let strict = prepared.strict();
    let carried = match plan {
        None => kept.unwrap_or(Carried::No),
        Some(plan) => copy(
            &plan,
            (
                prepared.checked.as_ref(),
                match (&prepared.choice, strict) {
                    (Some(_), _) => "nothing is started",
                    (None, true) => "it goes back on its old profile instead",
                    (None, false) => "moving it on a fresh conversation with its seed pack instead",
                },
            ),
            &target.agent,
            out,
            err,
        )?,
    };
    // AN ORCHESTRATOR'S CONVERSATION, PROVEN WHERE IT GOES: past the stop and
    // before any launch file or meta row moves, the store the successor will
    // resume from must hold it ([`crate::conversation::Probe::Found`]). Anything
    // less sends the seat back on its old profile ([`hold_back`]).
    if strict {
        let landed = moving.account.as_ref().is_some_and(|account| {
            carried.travelled()
                && crate::run::probe_in(
                    moving.tool,
                    prior,
                    &crate::launch_cmd::Resolved::Path(account.path.clone()),
                    Some(Path::new(&before.work_dir)),
                ) == crate::conversation::Probe::Found
        });
        if !landed {
            let why = match &carried {
                Carried::Seeded(why) => why.clone(),
                _ => "the destination store does not hold it".to_owned(),
            };
            if prepared.choice.is_some() {
                writeln!(err, "Error: conversation {prior} cannot start ({why}).")?;
                return Err(Halt::End(broke));
            }
            return Err(hold_back(seat, before, prior, &why, err)?);
        }
    }
    let copied = carried.fate() == Fate::Carried;
    let chosen = prepared.choice.as_ref();
    Ok(Travel {
        carried: chosen.map_or(carried, |_| Carried::Chosen { copied }),
        planned,
        keep_on,
        marker,
    })
}

fn missing_guard(agent: &str) -> String {
    format!(
        "Error: '{agent}' records no launch or conversation to guard — nothing was stopped or \
         reseated."
    )
}

/// THE STRICT RESUME RECORD of an orchestrator's move, staged under the
/// lifecycle lock BEFORE the stop: one line for the seat as it is
/// (`<conversation> <current launch>`) and one for its successor
/// (`<conversation> <successor launch>`), published atomically. Every later
/// step then leaves a guarded seat behind it: a crash or a refusal before the
/// meta move leaves the old rows, which the first line binds, and the meta move
/// publishes the successor launch the second line already names, so no row is
/// ever exposed without its guard. The record is never removed: a launch id is
/// minted once, so a line naming no current launch binds nothing. A record ae
/// cannot write refuses the move with nothing stopped. The orchestrator's move
/// of another session's seat stages the same record at the stop's last word
/// instead ([`move_seat`]), so a stop its frame refuses binds nothing.
fn stage_guard(
    seat: &Admitted<'_>,
    locked: &[u8],
    (conversation, successor): (&str, &str),
    err: &mut impl Write,
) -> Result<(), Halt> {
    let target = &seat.target;
    let current = crate::lifecycle::meta_value(locked, &format!("launch_id.{}", target.slot));
    let refused = Halt::End(Ended::Refused(CauseClass::Other));
    // The seat as it is holds another conversation than a choice moves it to.
    let held = crate::lifecycle::meta_value(locked, &format!("harness_session.{}", target.slot));
    let held = if held.is_empty() { conversation } else { &held };
    if (current.is_empty() && held == conversation) || conversation.is_empty() {
        writeln!(err, "{}", missing_guard(&target.agent))?;
        return Err(refused);
    }
    let record = format!("{held} {current}\n{conversation} {successor}\n");
    let marker = crate::run::must_resume_marker(&seat.dir, &target.slot);
    // `publish_private` fsyncs the record before its rename, and the directory
    // is synced after it, before anything is stopped or cleared: a reboot never
    // keeps a cleared start marker or the successor rows without the record.
    let published = crate::store::publish_private(&marker, record.as_bytes())
        .and_then(|()| sync_dir(&seat.dir));
    if let Err(why) = published {
        writeln!(
            err,
            "Error: the strict resume record {} could not be made durable ({why}) — nothing \
             was stopped or reseated.",
            marker.display()
        )?;
        return Err(refused);
    }
    Ok(())
}

/// Make a renamed entry of `dir` durable: fsync the directory itself.
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(dir)
        .and_then(|directory| directory.sync_all())
}

/// A strict move ([`Prepared::strict`]) that could not prove its conversation
/// past the stop. Nothing of the seat has moved yet: its meta still names the
/// old profile, its launch files and start marker are in place, and a carry
/// only ever COPIES, so the source store is untouched. The OLD profile starts
/// again on the SAME conversation and the move refuses. For an orchestrator's
/// own seat that start runs under the strict resume its gate staged
/// ([`stage_guard`]), so it resumes exactly or leaves the pane at its shell; a
/// seat of another session resumes its untouched source as any start does.
fn hold_back(
    seat: &Admitted<'_>,
    before: &Proven,
    prior: &str,
    why: &str,
    err: &mut impl Write,
) -> Result<Halt, Halt> {
    let (target, was) = (&seat.target, &seat.was);
    let refused = Halt::End(Ended::Refused(CauseClass::Other));
    writeln!(
        err,
        "Error: '{}' could not keep conversation {prior} on '{}' ({why}) — a move that must \
         keep its conversation never lands on a fresh one, so it goes back on {was}, resuming \
         the same one.",
        target.agent, seat.to
    )?;
    match crate::seat_relaunch::start(
        &seat.dir,
        target,
        before,
        Timestamp::now(),
        RESEAT_VERB,
        err,
    )? {
        Started::Running { .. } => {}
        Started::NotPasted | Started::NotSeen => writeln!(
            err,
            "  '{}' did not start again — `relaunch {}` resumes conversation {prior}.",
            target.agent, target.agent
        )?,
    }
    Ok(refused)
}

/// The carry's COPY, with the proof its Check left, and what it says. One that
/// fails says what the move does `instead`.
fn copy(
    plan: &crate::carry::Plan,
    (checked, instead): (Option<&crate::carry::Crossing>, &str),
    agent: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Carried> {
    let (from, to) = plan.homes();
    // A move whose Check never ran — its working copy was not usable
    // then — copies with an empty proof, which archives nothing.
    let unproven = crate::carry::Proof::default();
    let proof = checked.map_or(&unproven, crate::carry::Crossing::proof);
    Ok(
        match crate::carry::run(plan, crate::carry::Mode::Copy(proof)) {
            Ok(crossing) => {
                // RULING 1: typing the reseat with the other account's
                // profile IS the consent, so there is no prompt — but the
                // crossing is never silent. Said HERE rather than with the
                // final line because it is true from this moment: the
                // bytes are in the other account whatever the steps below
                // decide, and the source is untouched either way.
                writeln!(
                    out,
                    "copied the files of conversation {} from {} to {}{}",
                    plan.id(),
                    from.display(),
                    to.display(),
                    if crossing.memory_kept {
                        " (the target already had a project memory; it was kept, never merged)"
                    } else {
                        ""
                    }
                )?;
                // WHAT IT ARCHIVED, said on the one line that names the
                // directory: the target account's own files were moved,
                // so the human is told where they are now.
                match crossing.archived() {
                    Some((count, dir)) => {
                        writeln!(
                            out,
                            "archived {} the target account held for this conversation in \
                         {} (moved aside, never deleted)",
                            crate::carry::files(count),
                            dir.display()
                        )?;
                        Carried::Archived {
                            count,
                            dir: dir.to_path_buf(),
                        }
                    }
                    None => Carried::Yes,
                }
            }
            Err(why) => {
                // RULING 4: the move still happens, on a fresh conversation
                // with the seed pack, and what failed is named.
                writeln!(
                    err,
                    "note: '{agent}' could not carry conversation {} from {} to {} ({why}) — \
                 {instead}.",
                    plan.id(),
                    from.display(),
                    to.display()
                )?;
                Carried::Seeded(why.to_string())
            }
        },
    )
}

/// THE SEED PACK, BUILT FIRST, because the pack reads the seat's recorded
/// first message and the cleanup removes that file. A CARRIED seat gets
/// neither: the conversation itself travelled, so there is nothing for ae to
/// tell the successor and nothing for a human to re-send by hand. A KEPT
/// seat's pack is built too but published only if its resume falls back
/// ([`finish`]): this is the last moment its first message is readable.
fn build_seed(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    travel: &Travel,
    broke: Ended,
    err: &mut impl Write,
) -> Result<Option<String>, Halt> {
    if seat.discard()
        || travel.carried.fate() == Fate::Carried
        || matches!(travel.carried, Carried::Chosen { .. })
    {
        return Ok(None);
    }
    let pack = match crate::seat_pack(
        seat.entry,
        &seat.dir,
        crate::doors::home().as_deref(),
        ask.now,
        &seat.target.agent,
    ) {
        Ok(pack) => crate::provenance::first_line(&crate::provenance::ctx(), &pack),
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was reseated.")?;
            return Err(Halt::End(broke));
        }
    };
    if !travel.keep_on
        && let Err(why) =
            crate::launch::publish_data(&seed_file(&seat.dir, &seat.target.agent), pack.as_bytes())
    {
        writeln!(err, "Error: {why}. Nothing was reseated.")?;
        return Err(Halt::End(broke));
    }
    Ok(Some(pack))
}

/// Every per-slot launch file goes, then a seat whose conversation travels
/// gets its start marker back.
fn clear_launch_files(
    seat: &Admitted<'_>,
    travel: &Travel,
    broke: Ended,
    err: &mut impl Write,
) -> Result<(), Halt> {
    let (target, carried, was) = (&seat.target, &travel.carried, &seat.was);
    let marker = &travel.marker;
    if let Err(why) = crate::run::clear_slot(&seat.dir, &target.slot) {
        // THE MARKER, BACK. `clear_slot` removes it FIRST and can fail on a
        // later file, and the meta has NOT moved — so the seat is still its old
        // self and still needs the marker its old self had. Only where a carry
        // was planned, because that is the one path where ae has just PROVEN
        // the marker was there; a seat that never started must not be handed
        // one it never had.
        let stranded = travel.planned && crate::launch::publish_data(marker, b"").is_err();
        let note = uncleared_note(stranded, carried.fate() == Fate::Carried);
        writeln!(
            err,
            "Error: the launch files of slot {} could not be cleared ({why}) — the seat was not \
             moved and '{}' still records {was}.{note}",
            target.slot, target.agent
        )?;
        return Err(Halt::End(broke));
    }
    // THE RESUME MARKER, PUT BACK. `clear_slot` removes it with the rest of the
    // slot's launch files, and `_run` reads exactly that file to decide between
    // creating a conversation and resuming one: without this the store would be
    // copied and the successor would then open a BRAND NEW conversation beside
    // it, which is the whole failure this slice exists to prevent. The write was
    // already proven possible before anything moved, so a failure here is a
    // transient one and is tried once more; a second failure REFUSES with the
    // meta unmoved, which is the seat's old self — it still records its old
    // profile, the SOURCE store is untouched and the copy already in the other
    // account is inert because no record names it, so re-running the same
    // reseat puts the marker back and carries again.
    if carried.travelled() {
        let mut back = crate::launch::publish_data(marker, b"");
        if back.is_err() {
            back = crate::launch::publish_data(marker, b"");
        }
        if let Err(why) = back {
            let copied = carried.fate() == Fate::Carried;
            writeln!(
                err,
                "Error: {why} — {}slot {} could not be marked as resuming, so the seat was not \
                 moved and '{}' still records {was}. Re-run the same reseat once {} can be \
                 written; until then relaunching '{}' would start a NEW conversation on its old \
                 account.{}",
                if copied {
                    "the conversation was copied but "
                } else {
                    ""
                },
                target.slot,
                target.agent,
                marker.display(),
                target.agent,
                if copied {
                    " The source account still holds the conversation; the copy in the other \
                     account is inert, since no record names it."
                } else {
                    ""
                }
            )?;
            return Err(Halt::End(broke));
        }
    }
    Ok(())
}

/// The meta rows move in ONE guarded replacement, then the seat is re-read:
/// the command, the tool and the conversation are the NEW profile's now, and
/// `start` pastes what `read_seat` composes from the moved rows.
fn publish_move(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    travel: &Travel,
    (prepared, staged, proven): (&Prepared, Option<&str>, Option<&str>),
    work_dir: String,
    broke: Ended,
    err: &mut impl Write,
) -> Result<Proven, Halt> {
    let (target, moving, carried) = (&seat.target, &seat.moving, &travel.carried);
    let prior = prepared.prior.as_str();
    // ONE account feeds both the pair's identity and a carried conversation's
    // rows ([`seat_conversation`]): `moving.account`, which `resolve_pair`
    // required, so the client and the store it names cannot disagree.
    let pair = moving
        .pair
        .as_deref()
        .zip(moving.account.as_ref())
        .map(|(client, account)| crate::meta::PairIdentity {
            client,
            config_home: &account.row,
            config_home_base: account.base.as_deref(),
        });
    let conversation = if matches!(carried, Carried::Chosen { .. }) {
        prior.to_owned()
    } else if crate::launch::takes_launch_session_id(moving.tool) {
        crate::launch::generate_uuid()
    } else {
        crate::launch::PENDING.to_owned()
    };
    // The watchdog owns the continuation of an orchestrator's own guarded move
    // only; a strict move of another session's seat stages a successor too.
    let orchestrator_continuation =
        prepared.guard.is_some() && staged.is_some() && target.slot == crate::watchdog::MAIN_SLOT;
    // A strict move's successor launch was minted and guarded before the stop
    // ([`stage_guard`]), so the row that names it is never exposed without its
    // strict resume record.
    let launch_id = crate::session_launch::launch_token(moving.tool, staged.map(ToOwned::to_owned));
    record_seat_launch(
        ask,
        seat,
        (&launch_id, proven.unwrap_or_default()),
        &moving.configured,
        err,
    );
    let moved = crate::meta::publish_proven_seat_move(
        &seat.dir,
        &target.slot,
        &target.agent,
        proven,
        &crate::meta::SeatMove {
            profile: &ask.parsed.profile,
            binary: &moving.binary,
            launch_id: &launch_id,
            conversation: seat_conversation(
                carried,
                moving.account.as_ref(),
                &conversation,
                ask.now,
            ),
            orchestrator_continuation,
            pair,
            tier: ask.parsed.tier.map(|(tier, _)| tier),
        },
        orchestrator_continuation && ask.parsed.route == Route::Requested,
        ask.parsed.no_slim,
    );
    require_publication(ask.parsed, target, moved, broke, err)?;
    ask.parsed.ended.borrow_mut().orchestrator_continuation = orchestrator_continuation;
    match start_seat(&seat.dir, &target.slot, moving) {
        Ok(read) => Ok(Proven {
            seat: read,
            agent_bin: moving.binary.clone(),
            work_dir,
            id_before: if carried.travelled() {
                prior.to_owned()
            } else {
                conversation
            },
        }),
        Err(why) => {
            writeln!(
                err,
                "Error: {why}. '{}' already records profile '{}' and its pane is at a shell, so \
                 `relaunch {}` finishes the move once the profile reads.",
                target.agent, ask.parsed.profile, target.agent
            )?;
            Err(Halt::End(Ended::Failed))
        }
    }
}

/// A failed publication cannot vouch for the current occupant. Withdraw the
/// owner's conversation retry while preserving the peer's evidence of a stop.
fn require_publication(
    parsed: &Parsed,
    target: &Target,
    result: Result<bool, crate::meta::RewriteError>,
    broke: Ended,
    err: &mut impl Write,
) -> Result<(), Halt> {
    use crate::meta::RewriteError;
    let unwritten = matches!(result, Err(RewriteError::NotWritten(_)));
    let (reason, ending) = match result {
        Ok(true) => return Ok(()),
        Ok(false) => (
            "ae could not verify the seat move and skipped the update".to_owned(),
            Ended::Failed,
        ),
        Err(RewriteError::NotWritten(why)) => {
            (format!("ae could not write the update ({why})"), broke)
        }
        Err(RewriteError::Unknown(why)) => (
            format!("ae wrote the update but it may not survive a crash ({why})"),
            Ended::Failed,
        ),
    };
    let mut report = parsed.ended.borrow_mut();
    let chosen = report.choice.is_some();
    if chosen {
        report.left = None;
    }
    drop(report);
    let recovery = if unwritten {
        let retry = if chosen {
            "repeat the intended reseat with the same conversation and destination"
        } else {
            "repeat the intended reseat with the same destination"
        };
        format!(
            "Confirm that the original seat still owns the slot and its pane is at a shell. \
             The name alone cannot prove ownership. Only then {retry}."
        )
    } else {
        "Check the seat and profile now recorded. Use `relaunch` only if you confirm the \
         intended seat owns the slot and its pane is at a shell."
            .to_owned()
    };
    writeln!(
        err,
        "Error: reseat of '{}' in slot {} of session '{}' stopped before start: {reason}. {recovery}",
        target.agent, target.slot, parsed.session
    )?;
    Err(Halt::End(ending))
}

/// The seat a move starts, read under the command its admission resolved, for
/// every move: a pair's command is the global definition its gate judged,
/// never a project overlay's redefinition, and a guarded orchestrator move's
/// is the model its gate judged. So the start runs exactly what the move's
/// seat-launch record names, and a config edit made during the move's own
/// stop applies at the next launch. A later `relaunch` reads the config again.
fn start_seat(dir: &Path, slot: &str, moving: &Moving) -> Result<crate::run::Seat, String> {
    crate::run::read_seat(dir, slot, Some(&moving.command))
}

/// The pasted tool was not seen: `_run` may have fallen back before its tool
/// failed — a fresh id proves that, and an unchanged one proves no resume
/// either.
fn not_seen(
    seat: &Admitted<'_>,
    profile: &str,
    seed: Option<&str>,
    at: &mut Record<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Ended> {
    let (dir, target) = (&seat.dir, &seat.target);
    let unproven =
        at.carry == Carried::Kept && !resume_fell_back(dir, target, seed, at, None, out, err)?;
    let mentions = if unproven {
        Mentions::NothingOfIt
    } else {
        Mentions::Conversation
    };
    record(dir, at, target, NOT_SEEN, mentions);
    writeln!(
        err,
        "Error: '{}' moved to '{profile}' and its tool was not seen: look at the pane; \
         `relaunch {}` finishes the move once it is back at a shell.",
        target.agent, target.agent
    )?;
    Ok(Ended::Failed)
}

/// PURE: what a TOOL CHANGE says before anything happens, a dead pane
/// included — `None` when the seat records no tool or keeps the one it has.
/// The successor cannot read the old tool's store, and ae looks for no
/// conversation its records do not name.
fn tool_change_note(
    agent: &str,
    profile: &str,
    from_binary: &str,
    to_binary: &str,
    prior: &str,
) -> Option<String> {
    if from_binary.is_empty() || from_binary == to_binary {
        return None;
    }
    Some(format!(
        "note: '{agent}' records {from_binary} and '{profile}' runs {to_binary}: if this move \
         succeeds it starts a fresh {to_binary} conversation{}. ae searches for no conversation \
         its records do not name; any other stays in its own account.",
        if crate::session_launch::capture::is_lowercase_uuid(prior) {
            format!(" and its recorded conversation {prior} stays behind as a predecessor")
        } else {
            String::new()
        }
    ))
}

/// PURE: how a refusal PAST THE STOP ends. A tool this move stopped is left
/// stopped, which is something done; a seat that was already dead is exactly
/// as it was, which is a refusal.
const fn past_the_stop(stopped: bool) -> Ended {
    if stopped {
        Ended::Failed
    } else {
        Ended::Refused(CauseClass::Other)
    }
}

/// PURE: what an uncleared slot adds to its refusal. A marker that could not be
/// put back is said first, because it changes what the next start does; a
/// carry has already written in the other account, so "nothing was touched"
/// would not be true of it and the inert copy is SAID.
const fn uncleared_note(stranded: bool, copied: bool) -> &'static str {
    match (stranded, copied) {
        (true, _) => {
            " Its start marker could not be put back either, so its next start would open a \
             NEW conversation beside the one it records."
        }
        (false, true) => {
            " Its start marker is back; the copy already in the other account is inert, since \
             no record names it."
        }
        (false, false) => "",
    }
}

/// PURE: what the seat move publishes for the conversation. A kept one stays;
/// a carried one is published in the SAME replacement as the account rows
/// that name its store, because a conversation whose store no row names is
/// the window a later reader would resolve to the home the seat just left;
/// every other move opens `id` fresh from `now`.
///
/// A carry proves an account, so a carried fate with none is unreachable; it is
/// spelled rather than unwrapped, and it is today's move.
fn seat_conversation<'a>(
    carried: &Carried,
    account: Option<&'a Account>,
    id: &'a str,
    now: Timestamp,
) -> crate::meta::Conversation<'a> {
    match (carried, account) {
        (Carried::Kept, _) => crate::meta::Conversation::Kept,
        (Carried::Chosen { .. }, Some(account)) => crate::meta::Conversation::Chosen {
            id,
            store: (&account.row, account.base.as_deref()),
        },
        (Carried::Yes | Carried::Archived { .. }, Some(account)) => {
            crate::meta::Conversation::Carried {
                config_home: &account.row,
                config_home_base: account.base.as_deref(),
            }
        }
        _ => crate::meta::Conversation::Fresh {
            id,
            capture_floor: now.epoch(),
        },
    }
}

/// A KEPT conversation is proven only by the id `_run` left: one that fell back
/// recorded a fresh id and gets the seed pack, and nothing says kept. A proven
/// keep is named on stdout only with a `kept_line`, for a tool seen running.
fn resume_fell_back(
    dir: &Path,
    target: &Target,
    seed: Option<&str>,
    at: &mut Record<'_>,
    kept_line: Option<&str>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<bool> {
    let id_now = crate::lifecycle::meta_value(
        &crate::meta::read_bytes(dir).unwrap_or_default(),
        &format!("harness_session.{}", target.slot),
    );
    if id_now == at.prior {
        if let Some(change) = kept_line {
            writeln!(
                out,
                "kept conversation {} from profile '{}' to '{}'{change}",
                at.prior, at.from, at.to
            )?;
        }
        return Ok(false);
    }
    // The resume opened it, and its tool went on in a copy.
    if crate::forkid::copy_recorded(dir, &target.slot) {
        return Ok(false);
    }
    let file = seed_file(dir, &target.agent);
    writeln!(
        out,
        "could not keep conversation {} (resume fell back) — its seed pack is {}",
        at.prior,
        file.display()
    )?;
    at.carry = Carried::Seeded("resume fell back".to_owned());
    if let Some(pack) = seed
        && let Err(why) = crate::launch::publish_data(&file, pack.as_bytes())
    {
        writeln!(err, "note: the seed could not be kept on disk ({why}).")?;
    }
    Ok(true)
}

/// The account-consent dialog the successor drew holds for the human BEFORE
/// any turn: no byte reaches it, and the committed move is no success. An
/// allow-listed copy between two global clients answers it instead. `None` is
/// the hold, recorded and said; otherwise the note the success line carries.
fn consent(
    dir: &Path,
    target: &Target,
    tool: ToolKind,
    at: &Record<'_>,
    (profile, launch): (&str, &str),
    err: &mut impl Write,
) -> io::Result<Option<String>> {
    let actor = if at.caller.display.is_empty() {
        "human"
    } else {
        &at.caller.display
    };
    match crate::seat_relaunch::after_start(
        dir,
        target,
        tool,
        (at.from, &at.from_store),
        profile,
        actor,
        (at.carry.fate() == Fate::Carried).then_some((at.prior, launch)),
    ) {
        crate::seat_relaunch::Consent::Held(line) => {
            record(dir, at, target, &line, Mentions::Conversation);
            writeln!(err, "{line}")?;
            Ok(None)
        }
        crate::seat_relaunch::Consent::Copied(note) => Ok(Some(note)),
        crate::seat_relaunch::Consent::Clear => Ok(Some(String::new())),
    }
}

/// Everything past the lock: the tool's own launch turn, the seed turn, the
/// post-launch capture, the last identity check and the exit rule.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the frozen helper's inputs and order, spelled out rather than bundled"
)]
fn finish(
    dir: &Path,
    target: &Target,
    proven: &Proven,
    (resuming_seat, held): (bool, &(Option<String>, String)),
    parsed: &Parsed,
    seed: Option<&str>,
    at: &mut Record<'_>,
    change: &str,
    out: &mut impl Write,
    err: &mut impl Write,
    progress: &mut SeatWait<'_>,
) -> io::Result<Ended> {
    use crate::session_launch::TurnOutcome;

    let tool = proven.seat.tool;
    let launch = proven.seat.launch_id.as_str();
    let Some(copied) = progress.during(": checking for an account question", || {
        consent(dir, target, tool, at, (&parsed.profile, launch), err)
    })?
    else {
        return Ok(Ended::Held);
    };
    let expected = at.carry.travelled().then_some(at.prior);
    let opened = crate::seat_relaunch::opened(dir, target, tool, expected);
    let elsewhere = matches!(opened, Some(Opened::Elsewhere(_)));
    let kept = crate::seat_relaunch::spoken(change, opened.as_ref());
    let kept = (!elsewhere).then_some(kept.as_str());
    let seed =
        if at.carry == Carried::Kept && !resume_fell_back(dir, target, seed, at, kept, out, err)? {
            None
        } else {
            seed
        };
    // A resume that fell back opened nothing it was asked for, and says so.
    let opened = opened.filter(|_| at.carry.travelled());
    if elsewhere && opened.is_some() {
        at.carry = Carried::Elsewhere;
    }
    // A conversation that came along still owes what is open, so it gets the turn of a
    // refresh. A move of ae's own has its continuation for that: never two turns.
    let goes_on = resuming_seat
        && matches!(at.carry.fate(), Fate::Carried | Fate::Kept)
        && !matches!(parsed.route, Route::Automatic | Route::Requested)
        && tool.proves_instructions();
    let owed = goes_on
        .then(|| {
            let seat = (&*proven.seat.session, &*target.slot, &*target.agent);
            crate::session_launch::LaunchTurn::resumed(dir, seat, tool, held)
        })
        .flatten();
    let mut deliver = |text: &str| {
        let submit = || {
            crate::session_launch::deliver_launch_turn(
                dir,
                &target.server,
                &target.slot,
                &target.pane,
                tool,
                text,
                crate::session_launch::OnHumanPrompt::FailFast,
                err,
            )
        };
        if tool.input_model() == crate::tool::InputModel::StyleDelimited {
            progress.turn(submit)
        } else {
            progress.during(": it has not accepted the start text yet", submit)
        }
    };
    // The tool's OWN launch turn first, where its adapter has one: codex's
    // rollout does not exist until a user turn, and the registration handshake
    // it carries must not be buried under a 24 KB seed. The turn of a refresh
    // takes its place.
    let registration = crate::session_launch::launch_turn_is_pasted(tool, resuming_seat)
        .then(|| crate::launch::initial_prompt_for(tool, dir, &target.slot))
        .filter(|prompt| !prompt.is_empty());
    let prompt = owed.as_ref().map(|turn| turn.text.clone()).or(registration);
    let launch_turn = match prompt {
        Some(prompt) => Some(deliver(&prompt)?),
        None => None,
    };
    if let Some((turn, outcome)) = owed.zip(launch_turn) {
        turn.settle(dir, &target.slot, outcome);
    }
    // THE SEED, as ae's own setup turn: `deliver_launch_turn` pastes its text
    // verbatim, so the marker is put on here by the ONE owner that spells it.
    // A CARRIED seat is handed none: it resumed the conversation itself, and a
    // pack recounting what it already remembers would be noise on its first
    // turn.
    let seed_turn = match seed.filter(|_| launch_turn != Some(TurnOutcome::Stopped)) {
        Some(seed) => Some(deliver(seed)?),
        None => None,
    };
    if seed.is_some() && seed_turn.is_none() {
        let file = seed_file(dir, &target.agent);
        writeln!(err, "ae: seed not sent. Check {}.", file.display())?;
    }
    // Only a slot that reads `pending` NOW needs capturing: `_run`'s own
    // in-pane fallback may have cleared it after the move.
    let id_after = crate::lifecycle::meta_value(
        &crate::meta::read_bytes(dir).unwrap_or_default(),
        &format!("harness_session.{}", target.slot),
    );
    if tool.adapter().capture.is_needed() && id_after == crate::launch::PENDING {
        crate::session_launch::capture::start(
            dir,
            &[crate::session_launch::capture::Target {
                slot: target.slot.clone(),
                tool,
                pane: target.pane.clone(),
            }],
        );
    }
    // LAST: the new tool may have died while the turns were delivered, and
    // exit 0 means the seat is up NOW.
    if !crate::seat_relaunch::observe_identity(target, &proven.agent_bin, true) {
        record(dir, at, target, STOPPED_AFTER, Mentions::Conversation);
        writeln!(
            err,
            "Error: '{}' started on '{}' and is gone again (pane {}) — look at the pane.",
            target.agent, parsed.profile, target.pane
        )?;
        return Ok(Ended::Failed);
    }
    let (launch_ok, launch_word) =
        launch_turn.map_or((true, ""), crate::seat_relaunch::turn_verdict);
    // A seat that was handed no seed has no seed verdict to report, and says
    // what it DID instead: the conversation came with it.
    let went = match at.carry {
        Carried::Chosen { .. } => format!("conversation {} chosen", at.prior),
        _ => at.carry.fate().word().to_owned(),
    };
    let went = crate::seat_relaunch::spoken(&went, opened.as_ref());
    let (seed_ok, seed_note) = seed_turn.map_or((true, format!(", {went}")), |turn| {
        let (ok, word) = crate::seat_relaunch::turn_verdict(turn);
        (ok, format!(", seed {word}"))
    });
    let launch_note = if launch_word.is_empty() {
        String::new()
    } else {
        format!(", launch turn {launch_word}")
    };
    let reason = if parsed.route == Route::Peer {
        " at its usage limit"
    } else {
        ""
    };
    let line = format!(
        "{MOVED}{} (pane {}, slot {}) to {}{reason}{launch_note}{seed_note}{copied}",
        target.agent, target.pane, target.slot, parsed.profile
    );
    record(dir, at, target, &line, Mentions::Conversation);
    if !launch_ok || !seed_ok {
        let turns = [launch_turn, seed_turn];
        if turns.contains(&Some(TurnOutcome::Stopped)) {
            writeln!(err, "Error: {line} — inspect the pane.")?;
            return Ok(Ended::Failed);
        }
        let blocked = turns.contains(&Some(TurnOutcome::Blocked));
        write!(
            err,
            "{}",
            never_landed(dir, target, &line, blocked, seed.is_some())
        )?;
        return Ok(Ended::Failed);
    }
    writeln!(out, "{line}")?;
    parsed.ended.borrow_mut().minted = Some(proven.seat.launch_id.clone());
    let kept = at.carry == Carried::Kept;
    let fate = match opened {
        Some(Opened::Unchecked) => Fate::Unchecked { kept },
        _ => at.carry.fate(),
    };
    Ok(Ended::Moved { fate })
}

/// A human-only prompt needs an answer first. Otherwise the turn may still
/// be in the pane, so check there before sending a kept seed by hand.
fn never_landed(dir: &Path, target: &Target, line: &str, blocked: bool, seeded: bool) -> String {
    let (why, first) = if blocked {
        (
            format!(
                ": pane {} waits on the prompt named above, which only the human may answer",
                target.pane
            ),
            format!("answer it in pane {}, then", target.pane),
        )
    } else {
        (
            " or is unconfirmed".to_owned(),
            format!("the seat is up; look at pane {} first", target.pane),
        )
    };
    let head = format!("Error: {line} — a turn never landed{why}.\n");
    let condition = match (blocked, seeded) {
        (true, false) => return head,
        (false, false) => return format!("{head}  {first}.\n"),
        (true, true) => ", if the seed is not there,",
        (false, true) => ", and if the seed is not there,",
    };
    format!(
        "{head}  {first}{condition} send its seed by hand: {}/send {} \"$(cat {})\"\n",
        dir.display(),
        target.agent,
        seed_file(dir, &target.agent).display()
    )
}

/// What every `reseat` record carries besides its outcome: WHO asked, and the
/// move itself.
///
/// The move is on the record because the meta only keeps the CURRENT profile:
/// a later reader asking what this seat used to run has the predecessor's id
/// in the roster but nothing that names the profile it ran under, and the
/// event is the only place that pairing can live.
struct Record<'a> {
    caller: &'a Caller,
    now: Timestamp,
    from: &'a str,
    to: &'a str,
    prior: &'a str,
    /// What became of the conversation. The FACT, not a rendered word: it
    /// decides both what the record says happened AND what it calls the id it
    /// names, and two fields that had to agree would be a way for them not to.
    /// [`Carried::No`] writes what a tool change always wrote, byte for byte.
    /// OWNED, because the verdict is only reached after the stop has already
    /// written its own record through this.
    carry: Carried,
    /// The store the seat's records named BEFORE the move: the source an
    /// account-consent hold names, never the dialog's text.
    from_store: String,
}

/// One `reseat` record for every attempt that REACHED the pane — the seat's
/// history is the only place a later reader can see that its TOOL changed, and
/// the only place that must not claim a paste that never was.
/// The event's own sentence. A row ae cannot prove reads `none`, and that
/// includes [`crate::launch::PENDING`]: it is the word for a conversation that
/// never resolved, `reseated` hands on no prior row for it, and an audit line
/// must not read as if one were being left behind.
///
/// The conversation id is filed under [`Carried::field`], which is the whole of
/// the difference: a carried conversation was not left behind, so calling it
/// `prior` in a durable record would be the opposite of what happened.
fn summary(
    outcome: &str,
    from: &str,
    to: &str,
    prior: &str,
    carry: &Carried,
    mentions: Mentions,
) -> String {
    let named = |value: &str| {
        if value.is_empty() || value == crate::launch::PENDING {
            "none".to_owned()
        } else {
            value.to_owned()
        }
    };
    let about = match mentions {
        Mentions::NothingOfIt => String::new(),
        Mentions::Conversation => {
            let word = carry.word();
            format!(
                ", {} {}{}",
                carry.field(),
                named(prior),
                if word.is_empty() {
                    String::new()
                } else {
                    format!(", {word}")
                }
            )
        }
    };
    format!("{outcome} [from {} to {to}{about}]", named(from))
}

/// Journal the [`crate::taskrec::SEAT_LAUNCH`] fact of `launch`, which replaces
/// `replaced`: before the move publishes `launch`, so no start of it, by this
/// move or any other path, can precede its fact. A failed append is said in
/// one warning line, itself unchecked: the fact never stops the move, and the
/// task view reads the start as unmatched.
fn record_seat_launch(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    (launch, replaced): (&str, &str),
    configured: &crate::birth::Configured,
    err: &mut impl Write,
) {
    let (dir, target) = (&seat.dir, &seat.target);
    let session_id = crate::meta::session_id_in(dir);
    let line = crate::taskrec::seat_launch_line(
        ask.now,
        if seat.caller.display.is_empty() {
            "human"
        } else {
            &seat.caller.display
        },
        &crate::taskrec::Seat {
            name: &target.agent,
            slot: &target.slot,
            session: &ask.parsed.session,
            session_id: &session_id,
        },
        (launch, replaced),
        configured,
    );
    if let Err(why) = crate::store::open(dir).append_event(&line) {
        let _ = writeln!(
            err,
            "ae: warning: the seat-launch record of '{}' could not be journaled ({why}); the move goes on",
            target.agent
        );
    }
}

fn record(dir: &Path, at: &Record<'_>, target: &Target, outcome: &str, mentions: Mentions) {
    let summary = summary(outcome, at.from, at.to, at.prior, &at.carry, mentions);
    let _ = crate::store::open(dir).append_event(&tracked::event_line(&EventFields {
        ts: at.now,
        // The caller's own display ref, exactly as `relaunch` records it: an
        // agent that moves a peer's seat must not appear in the audit trail as
        // the human, and a plain shell IS the human.
        actor: if at.caller.display.is_empty() {
            "human"
        } else {
            &at.caller.display
        },
        action: RESEAT_ACTION,
        target: &target.agent,
        reference: "",
        actor_slot: "",
        actor_session: "",
        target_slot: &target.slot,
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: &target.pane,
        target_session_uuid: "",
        caller_server: "",
        caller_pane: at.caller.pane.as_deref().unwrap_or_default(),
        caller_session_uuid: "",
        identity_gap: "",
        summary: &summary,
        body_file: "",
    }));
}

#[cfg(test)]
#[path = "reseat/leadfloor2_locked_source_spec.rs"]
mod leadfloor2_locked_source_spec;

#[cfg(test)]
#[path = "reseat/requested_guard_spec.rs"]
mod requested_guard_spec;

#[cfg(test)]
#[path = "reseat/tier_guard_tests.rs"]
mod tier_guard_tests;

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn only_a_move_without_a_choice_can_announce_a_fresh_conversation() {
        let line = "could not keep conversation old-id (missing transcript) — moving it on a fresh conversation with its seed pack instead";
        assert_eq!(
            super::unkept_line(false, "old-id", "missing transcript").as_deref(),
            Some(line)
        );
        assert_eq!(
            super::unkept_line(true, "old-id", "missing transcript"),
            None
        );
    }

    /// The typed unknown-frame row is due only for the dispatched route with
    /// both readings unknown and captured: every other route, a known or an
    /// uncaptured reading in either place, leaves no row.
    #[test]
    fn only_a_dispatched_stop_with_two_captured_unknown_readings_leaves_the_unknown_frame_row() {
        use super::{HarnessState, Route, unknown_frame_due};
        let unknown = (HarnessState::Unknown, false, Some("screen"));
        let uncaptured = (HarnessState::Unknown, false, None);
        let known = (HarnessState::Busy, false, Some("screen"));
        assert!(unknown_frame_due(Route::Dispatched, unknown, unknown));
        for (first, second) in [
            (unknown, known),
            (known, unknown),
            (known, known),
            (uncaptured, unknown),
            (unknown, uncaptured),
        ] {
            assert!(
                !unknown_frame_due(Route::Dispatched, first, second),
                "{first:?} {second:?}"
            );
        }
        for route in [Route::Manual, Route::Automatic, Route::Requested] {
            assert!(!unknown_frame_due(route, unknown, unknown), "{route:?}");
            assert!(!unknown_frame_due(route, unknown, known), "{route:?}");
            assert!(!unknown_frame_due(route, known, unknown), "{route:?}");
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a session meta and its config, then edits the config"
    )]
    fn every_move_starts_on_the_command_its_admission_resolved_whatever_the_config_says_since() {
        let dir = std::env::temp_dir().join(format!("ae-reseat-admitted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a session dir");
        let config = dir.join("config");
        let define = |model: &str| {
            std::fs::write(
                &config,
                format!("[profiles]\nmover = \"claude --model {model}\"\n"),
            )
            .expect("the global config");
        };
        define("admitted");
        let meta = format!(
            "session=admitted\nwork_dir={dir}\nconfig={config}\nseat.main=lead\nprofile.main=mover\nagent_bin.main=claude\n",
            dir = dir.display(),
            config = config.display()
        );
        std::fs::write(dir.join("meta"), &meta).expect("the session meta");
        let moving = super::resolve_profile(&dir, meta.as_bytes(), "mover", "lead")
            .expect("the move is admitted");
        // The config changes while the move stops the old tool.
        define("edited");
        let fresh = crate::run::read_seat(&dir, "main", None).expect("a fresh read");
        assert_eq!(
            fresh.command.as_str(),
            "claude --model edited",
            "the edit is what a later relaunch reads"
        );
        let started = super::start_seat(&dir, "main", &moving).expect("the move's start");
        assert_eq!(started.command.as_str(), "claude --model admitted");
        assert_eq!(
            crate::birth::configured(&started.command, started.tool, "mover"),
            moving.configured,
            "the start runs what the seat-launch record names"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_caller_with_no_seat_withdraws_the_orchestrators_request_from_outside() {
        let caller = |pane: Option<&str>, display: &str| super::Caller {
            pane: pane.map(str::to_owned),
            display: display.to_owned(),
        };
        assert_eq!(
            super::owner_cancel_refusal(&caller(None, "")),
            None,
            "a shell outside ae is the owner"
        );
        assert_eq!(
            super::owner_cancel_refusal(&caller(Some("%7"), "")),
            None,
            "a plain shell inside tmux carries no seat"
        );
        assert_eq!(
            super::owner_cancel_refusal(&caller(Some("%9"), "lead")),
            Some(
                "Error: only the orchestrator seat itself, or a shell outside ae, withdraws a \
                 queued reseat. Nothing was changed."
            ),
            "another seat is refused, in one readable sentence"
        );
    }

    /// A scratch directory of this test's own, under the system temp dir.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("aereseat.{}.{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a scratch dir");
        dir
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes its own scratch config; the boundary is about what PRODUCT \
                  code may reach, and tests/it/phase3.rs cuts at the test module"
    )]
    fn a_requested_move_stays_on_one_portable_adapter_whatever_travels_would_say() {
        let dir = scratch("portable");
        let config = dir.join("config");
        assert!(
            std::fs::write(
                &config,
                "[profiles]\nclaude-b = \"claude --model sonnet\"\n\
                 codex-b = \"codex --model gpt-b\"\n",
            )
            .is_ok(),
            "the session's recorded global config"
        );
        let meta = |bin: &str| {
            format!(
                "config={}\nseat.main=orchestrator\nagent_bin.main={bin}\n",
                config.display()
            )
        };
        let rule = |bin: &str, to: &str| {
            super::portable_same_adapter(&dir, meta(bin).as_bytes(), "main", to)
        };
        assert_eq!(
            rule("claude", "claude-b"),
            Ok(()),
            "claude carries portable files"
        );
        // A keep on codex's own store would pass `travels`; this rule refuses it.
        let codex = rule("codex", "codex-b").err().unwrap_or_default();
        assert!(
            codex
                .contains("the adapter of 'codex' does not carry a conversation as portable files"),
            "the same nonportable adapter: {codex}"
        );
        let cross = rule("claude", "codex-b").err().unwrap_or_default();
        assert!(
            cross.contains("runs binary 'codex', not the seat's recorded 'claude'"),
            "another adapter: {cross}"
        );
        let unrecorded = rule("", "claude-b").err().unwrap_or_default();
        assert!(
            unrecorded.contains("runs binary 'claude', not the seat's recorded ''"),
            "a seat that records no binary: {unrecorded}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn parsed(words: &[&str]) -> Result<(String, String, String), String> {
        super::parse(&argv(words)).map(|parsed| (parsed.session, parsed.agent, parsed.profile))
    }

    #[test]
    fn no_word_of_the_verb_reaches_the_legs_own_stop() {
        for word in ["--stop-quiet", "--quiet-start", "--quiet", "--stop-start"] {
            assert!(super::parse(&argv(&["work", "lead", "--using", "lunam", word])).is_err());
        }
        for words in [
            &["work", "lead", "--using", "lunam"][..],
            &["work", "lead", "--using", "lunam", "--stop-unknown"][..],
        ] {
            let stop = super::parse(&argv(words)).map(|parsed| parsed.stop);
            assert_ne!(stop, Ok(super::StopPolicy::QuietStart), "{words:?}");
        }
    }

    #[test]
    fn the_stop_flag_sits_anywhere_and_is_off_unless_it_is_typed() {
        // `--using`'s own rule, for the same reason: this is where a hand puts
        // a flag, and a seat must never be stopped by a spelling accident.
        for words in [
            &["work", "lead", "--using", "lunam", "--stop-unknown"][..],
            &["work", "--stop-unknown", "lead", "--using", "lunam"][..],
            &["--stop-unknown", "work", "lead", "--using", "lunam"][..],
        ] {
            let parsed = super::parse(&argv(words)).expect("a valid argv");
            assert_eq!(parsed.stop, super::StopPolicy::Unknown, "{words:?}");
            assert_eq!(parsed.agent, "lead", "{words:?}");
        }
        let plain = super::parse(&argv(&["work", "lead", "--using", "lunam"])).expect("valid");
        assert_eq!(plain.stop, super::StopPolicy::Proven, "the flag is opt-in");
        // And it is not a name: a seat called `--stop-unknown` cannot exist,
        // and the ladder must not swallow the word as one.
        assert_eq!(
            super::parse(&argv(&["work", "--stop-unknown", "--using", "lunam"]))
                .err()
                .as_deref(),
            Some(super::RESEAT_USAGE)
        );
    }

    #[test]
    fn a_caller_the_stop_cannot_place_is_never_cleared_to_kill() {
        use super::CallerStanding;
        use crate::procs::Proc;
        // Parentage is the whole question, so one helper builds the rows.
        let row = |pid, ppid| Proc {
            pid,
            ppid,
            comm: "x".to_owned(),
        };
        let rows = vec![row(10, 1), row(20, 10), row(30, 20), row(40, 1)];
        // The command runs under the seat's own tool: ending it would kill the
        // process asking.
        assert_eq!(
            super::caller_standing(Some(10), Some(&rows), 30),
            CallerStanding::Under
        );
        assert_eq!(
            super::caller_standing(Some(10), Some(&rows), 40),
            CallerStanding::Clear
        );
        // Every gap refuses, NAMED, because ae may not end a tool it cannot
        // prove is not its own parent — a missing row included.
        let (full, broken) = (&rows[..], &[row(10, 1), row(50, 60)][..]);
        for (pane, table, me, gap) in [
            (None, Some(full), 40, "no pid for the pane"),
            (Some(10), None, 40, "table could not be read"),
            (Some(99), Some(full), 40, "pane's own process (pid 99)"),
            (Some(10), Some(full), 77, "own process (pid 77) is not"),
            (Some(10), Some(broken), 50, "ancestry breaks at pid 60"),
        ] {
            let standing = super::caller_standing(pane, table, me);
            assert!(
                matches!(&standing, CallerStanding::Unprovable(why) if why.contains(gap)),
                "{gap}: {standing:?}"
            );
        }
    }

    #[test]
    fn a_refresh_stands_clear_only_outside_the_pane_it_ends() {
        use crate::procs::Proc;
        let me = std::process::id();
        let table = |parent| {
            [(10, 1), (me, parent)].map(|(pid, ppid)| Proc {
                pid,
                ppid,
                comm: "x".to_owned(),
            })
        };
        assert_eq!(super::stands_clear(Some(10), Some(&table(1))), Ok(()));
        for (pane, rows, why) in [
            (Some(10), Some(table(10)), "under the seat's own pane"),
            (None, Some(table(1)), "cannot prove"),
            (Some(10), None, "cannot prove"),
        ] {
            let refused = super::stands_clear(pane, rows.as_ref().map(<[Proc; 2]>::as_slice));
            assert!(refused.is_err_and(|said| said.contains(why)), "{why}");
        }
    }

    #[test]
    fn a_name_that_leads_to_another_session_is_no_target() {
        let resolve = |session: &str| {
            let found = crate::tracked::Resolved {
                pane: "%7".to_owned(),
                agent: "lead".to_owned(),
                slot: "main".to_owned(),
                session: session.to_owned(),
            };
            crate::tracked::set_test_resolve(found, crate::inventory::ServerId::Ambient);
            super::resolve(Path::new("/nonexistent"), "lead", "s").map(|target| target.pane)
        };
        // A pane without a session stamp is judged by its other stamps.
        for session in ["s", ""] {
            assert_eq!(resolve(session), Ok("%7".to_owned()), "{session:?}");
        }
        let refused = resolve("other").expect_err("another session");
        assert!(refused.contains("is on session 'other'"), "{refused}");
    }

    #[test]
    fn a_timed_out_stop_tells_a_human_which_of_the_two_states_the_pane_is_in() {
        use crate::tmux::ObservedPaneProbe;
        let probe = |command: &str| ObservedPaneProbe {
            command: command.to_owned(),
            pid: Some(10),
        };
        // The respawn took and the shell is busy: waiting is what helps.
        let (holding, next) = super::stop_timeout_advice(Some(&probe("zsh")));
        assert!(holding.contains("under it"), "{holding}");
        assert!(next.contains("re-run"), "{next}");
        // Something else came back in the pane. Re-running cannot change that,
        // so the advice must not send a human round the same loop.
        let (holding, next) = super::stop_timeout_advice(Some(&probe("sleep")));
        assert!(holding.contains("'sleep'"), "{holding}");
        assert!(next.contains("will not help"), "{next}");
        let (holding, next) = super::stop_timeout_advice(None);
        assert!(holding.contains("stopped answering"), "{holding}");
        assert!(next.contains("look at the pane"), "{next}");
    }

    #[test]
    fn a_pane_is_back_at_a_shell_only_when_both_readings_prove_it() {
        use crate::procs::Proc;
        use crate::tmux::ObservedPaneProbe;
        let shell = |pid| ObservedPaneProbe {
            command: "zsh".to_owned(),
            pid,
        };
        let empty: Vec<Proc> = Vec::new();
        assert!(super::pane_back_at_shell(&shell(Some(10)), Some(&empty)));
        // A process under the shell is not an idle shell: the seat's tool may
        // be dying, or a human may have started something.
        let busy = vec![Proc {
            pid: 20,
            ppid: 10,
            comm: "vim".to_owned(),
        }];
        assert!(!super::pane_back_at_shell(&shell(Some(10)), Some(&busy)));
        // The tool still holds the foreground.
        assert!(!super::pane_back_at_shell(
            &ObservedPaneProbe {
                command: "codex".to_owned(),
                pid: Some(10),
            },
            Some(&empty)
        ));
        // EVERY gap is false, so the bounded wait times out and refuses rather
        // than calling a pane it could not read idle.
        assert!(!super::pane_back_at_shell(&shell(None), Some(&empty)));
        assert!(!super::pane_back_at_shell(&shell(Some(10)), None));
    }

    #[test]
    fn a_tree_running_a_harness_the_seat_does_not_record_is_never_stopped() {
        use crate::procs::Proc;
        use crate::seat_relaunch::{Recorded, Target};
        let row = |pid, ppid, comm: &str| Proc {
            pid,
            ppid,
            comm: comm.to_owned(),
        };
        let target = Target {
            agent: "colead".to_owned(),
            slot: "main".to_owned(),
            pane: "%68".to_owned(),
            server: crate::inventory::ServerId::Ambient,
        };
        let codex = Recorded {
            binary: "codex",
            profile: "opus5x",
        };
        // The recorded tool, its own helpers, and a harness under ANOTHER pane:
        // the tree is the seat's alone, so the stop goes on exactly as before.
        let own = vec![
            row(100, 1, "sh"),
            row(200, 100, "/opt/bin/codex"),
            row(210, 200, "node"),
            row(300, 1, "claude"),
        ];
        assert_eq!(super::mixed_refusal(&own, 100, &codex, &target), None);
        // A foreign harness anywhere in the tree refuses, naming each by tool,
        // pid and parent, and the records beside them.
        let mixed = vec![
            row(100, 1, "sh"),
            row(200, 100, "/opt/bin/codex"),
            row(210, 200, "/Users/x/.local/bin/claude"),
            row(220, 100, "gemini"),
        ];
        let line = super::mixed_refusal(&mixed, 100, &codex, &target).unwrap_or_default();
        for part in [
            "'colead' runs its recorded codex (profile 'opus5x') in pane %68",
            "claude (pid 210, parent 200), gemini (pid 220, parent 100)",
            "nothing was stopped",
            "Wait for it to exit, or end it yourself, then re-run the reseat",
        ] {
            assert!(line.contains(part), "{part:?} missing: {line}");
        }
        // A harness ae cannot place outside the tree is not proven absent.
        let unplaced = [row(100, 1, "sh"), row(900, 850, "claude")];
        let line = super::mixed_refusal(&unplaced, 100, &codex, &target).unwrap_or_default();
        assert!(
            line.contains(
                "claude (pid 900, which ae cannot place: its ancestry breaks at pid 850)"
            )
        );
        // The pane's OWN process is its tree too.
        assert!(
            super::mixed_refusal(&[row(100, 1, "grok")], 100, &codex, &target)
                .is_some_and(|line| line.contains("grok (pid 100, parent 1)"))
        );
    }

    #[test]
    fn a_frame_grammar_the_classifier_does_not_own_is_never_read_as_idle() {
        use crate::harness_state::{HarnessState, classify};
        use crate::tool::ToolKind;
        // Muse's adapter declares the BorderDelimited input model, which
        // routes it to CLAUDE's frame grammar — a grammar muse does not draw.
        // The stop therefore may never take a muse frame for an idle claude
        // one. Measured muse capture, plain, 80x24, its composer genuinely
        // idle: the row above the prompt is muse's own `── Voice input …`
        // rule, which is not a claude border, so the frame fails closed.
        let idle_muse =
            include_str!("../../tests/fixtures/runtime-identity/muse-idle-plain-80x24.txt");
        assert_eq!(classify(idle_muse, ToolKind::Muse), HarnessState::Unknown);
        // An unmodelled tool has no grammar at all, and an empty capture is
        // the shape a failed read takes.
        assert_eq!(
            classify(idle_muse, ToolKind::OpenCode),
            HarnessState::Unknown
        );
        assert_eq!(classify("", ToolKind::Claude), HarnessState::Unknown);
    }

    #[test]
    fn a_conversation_that_never_resolved_is_nothing_to_hand_on() {
        // The seat moved, and what it leaves behind is a word rather than an
        // id. The meta is already right — `reseated` writes no prior row it
        // cannot prove — and the audit line has to say the same thing.
        assert_eq!(
            super::summary(
                "reseated",
                "a",
                "b",
                crate::launch::PENDING,
                &super::Carried::No,
                super::Mentions::Conversation
            ),
            "reseated [from a to b, prior none]"
        );
        assert_eq!(
            super::summary(
                "reseated",
                "",
                "b",
                "11111111-1111-4111-8111-111111111111",
                &super::Carried::No,
                super::Mentions::Conversation
            ),
            "reseated [from none to b, prior 11111111-1111-4111-8111-111111111111]"
        );
        assert_eq!(
            super::Carried::Seeded("no transcript".to_owned()).word(),
            "seeded (no transcript)"
        );
    }

    /// The console reads a reseat's own words to know a seat moved after an
    /// ask: every record written past the meta move says so, the stop record
    /// written before it does not.
    #[test]
    fn only_a_record_written_after_the_move_says_the_seat_moved() {
        let record = |outcome: &str| {
            let (carry, mentions) = (super::Carried::No, super::Mentions::Conversation);
            super::summary(outcome, "a", "b", "", &carry, mentions)
        };
        let started = format!("{}lead (pane %1, slot main) to b", super::MOVED);
        for outcome in [started.as_str(), super::NOT_SEEN, super::STOPPED_AFTER] {
            assert!(super::moved_seat(&record(outcome)), "{outcome}");
        }
        for outcome in ["stopped claude in place (pane %1)", "reseat", ""] {
            assert!(!super::moved_seat(&record(outcome)), "{outcome}");
        }
        assert!(super::Carried::No.word().is_empty());
    }

    #[test]
    fn a_carried_conversation_is_never_recorded_as_the_one_left_behind() {
        const ID: &str = "11111111-1111-4111-8111-111111111111";
        // THE CARRY ARM. The id names the conversation that CONTINUES in the
        // other account, so the record must not file it under the word for what
        // a move abandoned. A reader scanning records for a dead conversation
        // would otherwise find a live one and act on it.
        assert_eq!(
            super::summary(
                "reseated",
                "a",
                "b",
                ID,
                &super::Carried::Yes,
                super::Mentions::Conversation
            ),
            format!("reseated [from a to b, conversation {ID}, carried]")
        );
        // THE OTHER ARM of the same question. A seeded move really did leave
        // that conversation behind — a fresh one and a seed pack took its
        // place — so `prior` is the truth there and stays.
        assert_eq!(
            super::summary(
                "reseated",
                "a",
                "b",
                ID,
                &super::Carried::Seeded("no transcript".to_owned()),
                super::Mentions::Conversation
            ),
            format!("reseated [from a to b, prior {ID}, seeded (no transcript)]")
        );
        // A move that was never a carry question at all records what a tool
        // change has always recorded, byte for byte.
        assert_eq!(
            super::summary(
                "reseated",
                "a",
                "b",
                ID,
                &super::Carried::No,
                super::Mentions::Conversation
            ),
            format!("reseated [from a to b, prior {ID}]")
        );
        // THE STOP names no conversation at all, whatever the fate field would
        // have said: ending a tool in a pane is not an event about a
        // conversation, and this one is written BEFORE the carry verdict, so
        // any word here would be a guess.
        for fate in [
            super::Carried::No,
            super::Carried::Yes,
            super::Carried::Seeded("no transcript".to_owned()),
        ] {
            assert_eq!(
                super::summary(
                    "stopped claude in place (pane %0)",
                    "a",
                    "b",
                    ID,
                    &fate,
                    super::Mentions::NothingOfIt
                ),
                "stopped claude in place (pane %0) [from a to b]"
            );
        }
    }

    #[test]
    fn the_flag_sits_anywhere_and_every_other_dash_word_is_refused() {
        let want = Ok(("work".to_owned(), "lead".to_owned(), "lunam".to_owned()));
        // Where a hand puts it: after the names, between them, in front, and
        // in the `=` spelling a shell completion produces.
        for words in [
            &["work", "lead", "--using", "lunam"][..],
            &["work", "--using", "lunam", "lead"][..],
            &["--using", "lunam", "work", "lead"][..],
            &["work", "lead", "--using=lunam"][..],
        ] {
            assert_eq!(parsed(words), want, "{words:?}");
        }
        // A dash word is never a name: swallowing one would reseat a seat the
        // caller did not type.
        assert_eq!(
            parsed(&["work", "-f", "lead", "--using", "lunam"]),
            Err("Error: unknown flag '-f'.".to_owned())
        );
    }

    #[test]
    fn an_incomplete_argv_names_what_is_missing() {
        assert_eq!(parsed(&[]), Err(super::RESEAT_USAGE.to_owned()));
        assert_eq!(parsed(&["work"]), Err(super::RESEAT_USAGE.to_owned()));
        assert_eq!(
            parsed(&["work", "lead", "extra", "--using", "lunam"]),
            Err(super::RESEAT_USAGE.to_owned())
        );
        assert_eq!(
            parsed(&["work", "lead"]),
            Err("Error: reseat needs --using <profile>.".to_owned())
        );
        assert_eq!(
            parsed(&["work", "lead", "--using"]),
            Err("Error: --using needs a profile name.".to_owned())
        );
    }

    #[test]
    fn a_client_override_splits_into_the_bare_profile_and_its_label() {
        // The grammar a launch `--seat` and a spawn use: one `@` splits, every
        // later row carries the bare profile, and a malformed value is refused
        // naming it.
        let split = |words: &[&str]| {
            super::parse(&argv(words)).map(|parsed| (parsed.profile, parsed.client))
        };
        assert_eq!(
            split(&["work", "lead", "--using", "lunam@cc-work"]),
            Ok(("lunam".to_owned(), Some("cc-work".to_owned())))
        );
        assert_eq!(
            split(&["work", "lead", "--using=lunam"]),
            Ok(("lunam".to_owned(), None))
        );
        for bad in ["lunam@", "@cc-work", "lunam@cc@work"] {
            let refusal = split(&["work", "lead", "--using", bad]).expect_err("malformed");
            assert!(
                refusal.contains(&format!("'{bad}' is not <profile> or <profile>@<client>")),
                "{refusal}"
            );
        }
    }

    /// The nothing-to-move half beside the profile compare: a bare request
    /// asks for the profile's own account, a pair for exactly its label, and
    /// only a USABLE recorded label is somewhere else.
    #[test]
    fn a_same_profile_move_is_nothing_only_on_the_client_already_recorded() {
        use crate::meta::RecordedClient::{Invalid, Label, Missing};
        let label = Label("cc-work".to_owned());
        assert!(super::same_client(None, &Missing));
        assert!(super::same_client(None, &Invalid));
        assert!(!super::same_client(None, &label));
        assert!(super::same_client(Some("cc-work"), &label));
        assert!(!super::same_client(Some("cc-p"), &label));
        assert!(!super::same_client(Some("cc-work"), &Missing));
        assert!(!super::same_client(Some("cc-work"), &Invalid));
    }

    #[test]
    fn the_seed_is_published_beside_the_meta_under_the_seats_own_name() {
        // Named for the SEAT, not the slot: it is what a human `cat`s when a
        // turn did not land, and the refusal that says so prints this path.
        assert_eq!(
            super::seed_file(Path::new("/s/work"), "colead"),
            Path::new("/s/work/seed.colead.md")
        );
        // A name that is not a filename component cannot escape the session
        // directory, whatever put it in the meta or the pane option. The dot
        // SURVIVES, because a slot is `spawned.0` and the sanitiser is shared;
        // what cannot survive is the separator, so `..` is inert here.
        let escaped = super::seed_file(Path::new("/s/work"), "../../etc/x");
        assert_eq!(escaped, Path::new("/s/work/seed..._.._etc_x.md"));
        assert_eq!(escaped.parent(), Some(Path::new("/s/work")));
    }

    /// The two failure texts. A blocked turn names the pane and the answer
    /// first; an unblocked one may stand in the pane, so it says it may be
    /// unconfirmed and sends the human there, before any hand-send; a move with
    /// no kept seed prints no hand-send at all.
    #[test]
    fn a_turn_a_human_prompt_blocked_starts_its_next_step_with_the_answer() {
        let target = crate::seat_relaunch::Target {
            agent: "scout".to_owned(),
            slot: "spawned.0".to_owned(),
            pane: "%7".to_owned(),
            server: crate::inventory::ServerId::Ambient,
        };
        let dir = Path::new("/s/work");
        let send = "send its seed by hand: /s/work/send scout \"$(cat /s/work/seed.scout.md)\"";
        assert_eq!(
            super::never_landed(dir, &target, "moved", true, true),
            format!(
                "Error: moved — a turn never landed: pane %7 waits on the prompt named above, \
                 which only the human may answer.\n  answer it in pane %7, then, if the seed is not there, {send}\n"
            )
        );
        assert_eq!(
            super::never_landed(dir, &target, "moved", false, true),
            format!(
                "Error: moved — a turn never landed or is unconfirmed.\n  \
                 the seat is up; look at pane %7 first, and if the seed is not there, {send}\n"
            )
        );
        assert_eq!(
            super::never_landed(dir, &target, "moved", false, false),
            "Error: moved — a turn never landed or is unconfirmed.\n  \
             the seat is up; look at pane %7 first.\n"
        );
        assert_eq!(
            super::never_landed(dir, &target, "moved", true, false),
            "Error: moved — a turn never landed: pane %7 waits on the prompt named above, \
             which only the human may answer.\n"
        );
    }

    #[test]
    fn compactrows_an_older_limit_gets_the_same_stop_proof_with_or_without_restored_files() {
        let prior = "❯ old turn\n  ⎿  You've hit your session limit · resets 3pm\n\n";
        let compact = |frame: &str| {
            let (_, tail) = frame.split_once("❯ /compact").expect("measured echo");
            // Synthetic short pane: put the old cell inside the last 20 rows
            // without moving it into the restored block.
            let (block, lower) = tail.split_once("\n─").expect("the upper border");
            format!("{prior}❯ /compact{}\n─{lower}", block.trim_end())
        };
        let plain = compact(include_str!(
            "../../tests/fixtures/harness-state/claude-compactrows-small-80.txt"
        ));
        let files = compact(include_str!(
            "../../tests/fixtures/harness-state/claude-compactrows-few-80.txt"
        ));
        let proven = |frame| {
            assert!(crate::watchdog::limit_rows(frame, "claude").is_some());
            super::limit_proven(frame, "claude", super::ToolKind::Claude)
        };
        assert!(proven(&plain));
        assert_eq!(proven(&plain), proven(&files));
    }

    /// The limit proof reads ONE capture two ways, and each half is pinned on
    /// its own: the vendor's own limit row, and the tool's own grammar
    /// recognising its input box — which it does only while the box is empty.
    /// A busy frame still proves the limit; the stop refuses it before asking.
    #[test]
    fn the_limit_is_proven_only_by_the_vendors_row_over_an_empty_box() {
        const LIMIT: &str = "❯ a synthetic prompt\n  ⎿  You've hit your session limit · resets 3pm\n     \
             /upgrade to increase your usage limit.\n\n";
        const RULE: &str = "────────────────────────────────────────────────────────────";
        let chrome = |prompt: &str| {
            format!(
                "{RULE}\n{prompt}\n{RULE}\n  🧠 Opus 5.5 (xhigh)  📁 repo  🌿 main\n  \
                 ⏵⏵ bypass permissions on (shift+tab to cycle)"
            )
        };
        let codex = "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage \
             to purchase more\ncredits or try again at Sep 26th, 2026 10:11 AM.\n\n\n› Ask Codex to \
             do anything\n\n  gpt-6-astra medium · ~/projects/ae · main · Context 51% used";
        for (capture, bin, limit, frame, proven) in [
            (
                format!("{LIMIT}{}", chrome("❯")),
                "claude",
                true,
                true,
                true,
            ),
            (
                format!("{LIMIT}{}", chrome("❯ half a sentence")),
                "claude",
                true,
                false,
                false,
            ),
            (
                format!("⏺ ok\n\n{}", chrome("❯")),
                "claude",
                false,
                true,
                false,
            ),
            (
                format!(
                    "{LIMIT}✳ Thinking… (3s · esc to interrupt)\n{}",
                    chrome("❯")
                ),
                "claude",
                true,
                true,
                true,
            ),
            (codex.to_owned(), "codex", true, true, true),
            (
                format!("{LIMIT}{}", chrome("❯")),
                "muse",
                false,
                true,
                false,
            ),
        ] {
            let tool = super::ToolKind::from_binary_name(bin);
            assert_eq!(
                crate::watchdog::limit_notice(&capture, bin).is_some(),
                limit,
                "{bin}: the limit row\n{capture}"
            );
            assert_eq!(
                crate::harness_state::read_frame(&capture, tool).is_some(),
                frame,
                "{bin}: the box\n{capture}"
            );
            assert_eq!(
                super::limit_proven(&capture, bin, tool),
                proven,
                "{bin}\n{capture}"
            );
        }
    }

    /// Each proof must hold on BOTH readings: a seat that reads idle or
    /// limited once and anything else the second time may have been handed
    /// work in between. Only `--stop-unknown` stops without a proof.
    #[test]
    fn a_stop_acts_only_on_a_proof_both_readings_agree_on() {
        use super::{HarnessState::Idle, HarnessState::Unknown, StopPolicy};
        for (first, second, proven) in [
            ((Idle, false), (Idle, false), true),
            ((Idle, false), (Unknown, false), false),
            ((Unknown, false), (Idle, false), false),
            ((Unknown, true), (Unknown, true), true),
            ((Unknown, true), (Unknown, false), false),
            ((Unknown, false), (Unknown, true), false),
            ((Unknown, false), (Unknown, false), false),
        ] {
            assert_eq!(
                super::may_stop(first, second, StopPolicy::Proven),
                proven,
                "{first:?} then {second:?}"
            );
            assert!(
                super::may_stop(first, second, StopPolicy::Unknown),
                "{first:?} then {second:?} under --stop-unknown"
            );
            assert_eq!(
                super::may_stop(first, second, StopPolicy::Idle),
                (first.0, second.0) == (Idle, Idle),
                "{first:?} then {second:?} for a refresh"
            );
        }
    }

    /// The orchestrator's move of another session's seat stops only on the
    /// limit proven on BOTH readings: two idle readings prove nothing for it.
    #[test]
    fn limitmove_only_a_limit_both_readings_prove_lets_the_orchestrator_stop() {
        use super::{HarnessState::Idle, HarnessState::Unknown, StopPolicy};
        for (first, second, proven) in [
            ((Idle, false), (Idle, false), false),
            ((Idle, true), (Idle, true), true),
            ((Unknown, true), (Unknown, true), true),
            ((Unknown, true), (Idle, false), false),
            ((Idle, false), (Unknown, true), false),
            ((Unknown, false), (Unknown, false), false),
        ] {
            assert_eq!(
                super::may_stop(first, second, StopPolicy::Limit),
                proven,
                "{first:?} then {second:?} under the limit policy"
            );
        }
    }

    /// The limit refusal judges an idle box as no proof: it names the missing
    /// limit row, or the missing frame, never a frame that "changed".
    #[test]
    fn limitmove_an_idle_box_is_refused_for_its_missing_limit_row() {
        use super::{HarnessState::Idle, limit_why};
        const IDLE: &str =
            include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        let tool = super::ToolKind::Claude;
        let idle = (Idle, false, Some(IDLE));
        assert_eq!(limit_why(idle, idle, "claude", tool), "no limit row");
        let blind = (Idle, false, None);
        assert_eq!(limit_why(blind, idle, "claude", tool), "no frame");
        assert_eq!(limit_why(idle, blind, "claude", tool), "no limit row");
    }

    /// A seat whose tool is not running shows no limit: the limit policy
    /// refuses it, and every other policy leaves it to the dead proof.
    #[test]
    fn limitmove_a_seat_with_no_running_tool_is_no_limit_proof() {
        use super::{CauseClass, Stop, StopPolicy, not_running};
        let target = crate::seat_relaunch::Target {
            agent: "lead".to_owned(),
            slot: "main".to_owned(),
            pane: "%9".to_owned(),
            server: crate::inventory::ServerId::Ambient,
        };
        for policy in [
            StopPolicy::Idle,
            StopPolicy::Proven,
            StopPolicy::Unknown,
            StopPolicy::QuietStart,
        ] {
            let mut err = Vec::new();
            assert!(matches!(
                not_running(policy, &target, &mut err),
                Ok(Stop::NotRunning)
            ));
            assert!(err.is_empty(), "{policy:?} says nothing");
        }
        let mut err = Vec::new();
        assert!(matches!(
            not_running(StopPolicy::Limit, &target, &mut err),
            Ok(Stop::Refused(CauseClass::UnknownFrame))
        ));
        let said = String::from_utf8_lossy(&err);
        assert!(
            said.starts_with("Error: limit not proven (no running tool) — ")
                && said.contains("'lead' in pane %9 shows none. Nothing was stopped or reseated."),
            "{said}"
        );
    }

    /// The owner's command names the move as typed, a client included.
    #[test]
    fn limitmove_the_owner_command_is_the_move_as_typed() {
        let owned =
            |words: &[&str]| super::parse(&argv(words)).map(|parsed| super::owner_command(&parsed));
        assert_eq!(
            owned(&["work", "lead", "--using", "opus"]).as_deref(),
            Ok("ae reseat work lead --using opus")
        );
        assert_eq!(
            owned(&["work", "lead", "--using=opus@cc-work"]).as_deref(),
            Ok("ae reseat work lead --using opus@cc-work")
        );
        // A word that is no plain name is pasted back literally, quoted.
        assert_eq!(
            owned(&["my work", "lead;rm", "--using", "it's"]).as_deref(),
            Ok("ae reseat 'my work' 'lead;rm' --using 'it'\\''s'")
        );
        assert_eq!(super::pasteable("-x"), "'-x'");
        assert_eq!(super::pasteable(""), "''");
        assert_eq!(super::pasteable("opus5.5_x-1"), "opus5.5_x-1");
        // A tier flag rides along, and a tier-only move stays one.
        assert_eq!(
            owned(&["work", "lead", "--fast"]).as_deref(),
            Ok("ae reseat work lead --fast")
        );
        assert_eq!(
            owned(&["work", "lead", "--using", "sol", "--no-fast"]).as_deref(),
            Ok("ae reseat work lead --using sol --no-fast")
        );
    }

    /// The source a tier move compares under the lock: the profile, with the
    /// client when the seat records a usable label, spelled as
    /// `Admitted::from`; a slot the record lacks reads empty.
    #[test]
    fn the_locked_source_spells_the_recorded_profile_and_client() {
        let text = "seat.main=lead\nprofile.main=sol\nclient.main=alt\n\
                    seat.worker.0=colead\nprofile.worker.0=opus\n";
        assert_eq!(super::locked_source(text.as_bytes(), "main"), "sol@alt");
        assert_eq!(super::locked_source(text.as_bytes(), "worker.0"), "opus");
        assert_eq!(super::locked_source(text.as_bytes(), "spawned.9"), "");
    }

    /// Under the lock, a same-pair tier move onto the tier the seat already
    /// records refuses (a concurrent reseat did it), a damaged row refuses,
    /// and another tier or another pair runs.
    #[test]
    fn the_locked_tier_refuses_a_landed_same_pair_move_and_damage() {
        use crate::meta::Tier;
        let fast = b"seat.main=lead\ntier.main=fast\n";
        let refused = super::locked_tier_refusal(fast, "main", Tier::Fast, true, "lead");
        assert!(
            refused.as_deref().is_some_and(|why| why.contains("'lead'")
                && why.contains("fast tier")
                && why.contains("nothing was stopped")),
            "{refused:?}"
        );
        assert_eq!(
            super::locked_tier_refusal(fast, "main", Tier::Standard, true, "lead"),
            None
        );
        assert_eq!(
            super::locked_tier_refusal(fast, "main", Tier::Fast, false, "lead"),
            None
        );
        assert_eq!(
            super::locked_tier_refusal(b"seat.main=lead\n", "main", Tier::Fast, true, "lead"),
            None
        );
        let damaged = b"seat.main=lead\ntier.main=fast\ntier.main=fast\n";
        let refused = super::locked_tier_refusal(damaged, "main", Tier::Standard, false, "lead");
        assert!(
            refused
                .as_deref()
                .is_some_and(|why| why.starts_with("Error: seat main:")
                    && why.ends_with("Nothing was reseated.")),
            "{refused:?}"
        );
    }

    /// An unknown verdict proves the limit when only blank rows, an echo and the
    /// vendor's limit rows follow the cell, never over a work row, and never
    /// over a nearest row that is neither the cell nor such furniture.
    #[test]
    fn a_limit_over_an_echo_is_proven_and_over_work_is_not() {
        const LIMITED: &str =
            include_str!("../../tests/fixtures/harness-state/claude-limit-2.1.296-180x50.txt");
        const DONE: &str = "✻ Baked for 0s · done 10:23 AM";
        let tool = super::ToolKind::Claude;
        for (below, proven) in [
            (DONE, true),
            ("", true),
            ("❯ please continue", true),
            ("❯ first\n  second", true),
            ("⏺ Running a tool", false),
            ("❯ one\n\n⏺ Running a tool", false),
            ("✻ Sautéed for 6s", false),
        ] {
            let frame = LIMITED.replacen(DONE, below, 1);
            assert_eq!(
                super::limit_proven(&frame, "claude", tool),
                proven,
                "{below}"
            );
        }
    }

    /// The refusal's first clause names the first reading that proves nothing;
    /// readings that each prove, but not alike, say the frame changed.
    #[test]
    fn a_refusal_names_the_first_reading_that_proves_nothing() {
        use super::{HarnessState::Idle, HarnessState::Unknown, refusal_why};
        const LIMITED: &str =
            include_str!("../../tests/fixtures/harness-state/claude-limit-2.1.296-180x50.txt");
        const IDLE: &str =
            include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        let tool = super::ToolKind::Claude;
        let working = LIMITED.replace("✻ Baked for 0s · done 10:23 AM", "⏺ a \"tool\" row");
        for (first, second, why) in [
            // No capture, a box that reads no frame: nothing to prove.
            ((Unknown, false, None), (Idle, false, None), "no frame"),
            (
                (Unknown, false, Some("not a claude frame")),
                (Unknown, false, Some(IDLE)),
                "no frame",
            ),
            // A frame with no limit cell in view.
            (
                (Unknown, false, Some(IDLE)),
                (Idle, false, None),
                "no limit row",
            ),
            // A row after the cell: quoted, its double quotes removed.
            (
                (Unknown, false, Some(working.as_str())),
                (Unknown, false, Some(IDLE)),
                "row after the limit row: \"⏺ a tool row\"",
            ),
            // The FIRST failing reading decides, not the second.
            (
                (Idle, false, None),
                (Unknown, false, Some(working.as_str())),
                "row after the limit row: \"⏺ a tool row\"",
            ),
            // Each reading proves on its own, in different ways.
            (
                (Idle, false, None),
                (Unknown, true, None),
                "the frame changed between the two readings",
            ),
            (
                (Unknown, true, None),
                (Idle, false, None),
                "the frame changed between the two readings",
            ),
        ] {
            assert_eq!(
                refusal_why(first, second, "claude", tool),
                why,
                "{first:?} then {second:?}"
            );
        }
    }

    /// The measured real frame must justify the limit stop on BOTH captures.
    /// One limited frame beside an unreadable, unproven frame cannot do so.
    #[test]
    fn limitstop_the_real_limit_requires_two_proven_captures() {
        const REAL: &str =
            include_str!("../../tests/fixtures/harness-state/claude-limit-2.1.296-180x50.txt");
        let limited = (
            crate::harness_state::classify(REAL, super::ToolKind::Claude),
            super::limit_proven(REAL, "claude", super::ToolKind::Claude),
        );
        let unread = (super::HarnessState::Unknown, false);
        assert!(
            super::may_stop(limited, limited, super::StopPolicy::Proven),
            "two real terminal usage-limit captures must authorize the proven stop"
        );
        assert!(
            !super::may_stop(limited, unread, super::StopPolicy::Proven),
            "a limit only in the first read must refuse"
        );
        assert!(
            !super::may_stop(unread, limited, super::StopPolicy::Proven),
            "a limit only in the second read must refuse"
        );
    }

    #[test]
    fn limitstop_measured_cancelled_continue_is_finished_only_when_current() {
        const CANCELLED: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-limit-cancelled-2.1.296-180x50.txt"
        );
        let current = (
            crate::harness_state::classify(CANCELLED, super::ToolKind::Claude),
            super::limit_proven(CANCELLED, "claude", super::ToolKind::Claude),
        );
        assert!(
            super::may_stop(current, current, super::StopPolicy::Proven),
            "measured cancelled continuation with an empty box is a finished limit on both reads"
        );
        let historical = CANCELLED.replace(
            "⏺ Automatic continue cancelled · /rate-limit-options to re-arm",
            "⏺ Automatic continue cancelled · /rate-limit-options to re-arm\n\n⏺ Running a tool after the earlier limit",
        );
        assert_eq!(
            crate::harness_state::classify(&historical, super::ToolKind::Claude),
            super::HarnessState::Unknown,
            "newest current row is unproven"
        );
        assert!(
            crate::watchdog::limit_notice(&historical, "claude").is_some(),
            "limit still visible"
        );
        let active = (
            super::HarnessState::Unknown,
            super::limit_proven(&historical, "claude", super::ToolKind::Claude),
        );
        assert!(
            !super::may_stop(active, active, super::StopPolicy::Proven),
            "a historical cancelled row above an unproven current turn cannot authorize stopping"
        );
        assert!(
            !super::may_stop(current, active, super::StopPolicy::Proven),
            "both reads must prove finished"
        );
        assert!(
            !super::may_stop(active, current, super::StopPolicy::Proven),
            "second read cannot repair the first"
        );
    }

    /// Claude's `/rate-limit-options` menu replaces the box, so the frame
    /// grammar reads nothing there: the menu as the live bottom, with no turn
    /// drawn above its rule, is the limit proof on both reads, and a menu
    /// that is only quoted above a drawn box, or sits under a running turn,
    /// proves nothing.
    #[test]
    fn a_claude_limit_menu_is_a_limit_proof_only_as_the_live_bottom_with_no_turn_above() {
        const MENU: &str =
            include_str!("../../tests/fixtures/claude-limit-menu/claude-limit-menu-39col.txt");
        let claude = super::ToolKind::Claude;
        assert_eq!(
            crate::harness_state::read_frame(MENU, claude),
            None,
            "the menu draws no box: only the menu reading can prove this frame"
        );
        let read = (
            crate::harness_state::classify(MENU, claude),
            super::limit_proven(MENU, "claude", claude),
        );
        assert_eq!(read, (super::HarnessState::Unknown, true));
        assert!(
            super::may_stop(read, read, super::StopPolicy::Proven),
            "the measured menu is a finished limit on both reads"
        );

        let busy = include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt")
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!busy.is_empty(), "the measured busy row");
        let running = MENU.replace("✻ Sautéed for 6s · done Tuesday 3:03 PM", busy);
        assert!(
            crate::watchdog::limit_notice(&running, "claude").is_some(),
            "still the limit"
        );
        assert!(
            !super::limit_proven(&running, "claude", claude),
            "a turn above the dialog's rule is no proof"
        );
        let quoted = format!(
            "{MENU}\n────────────────────────────────────────\n❯\u{a0}\n\
             ────────────────────────────────────────\n  🧠 Opus 5.5 (xhigh)\n  ⏵⏵ accept edits on\n"
        );
        assert!(
            !super::limit_proven(&quoted, "claude", claude),
            "a menu quoted above a drawn box is no proof"
        );
        for bin in ["codex", "muse", "opencode"] {
            let tool = super::ToolKind::from_binary_name(bin);
            assert!(!super::limit_proven(MENU, bin, tool), "{bin}");
        }
    }

    #[test]
    fn the_december_claude_limit_menu_proves_both_readings_of_a_dispatched_stop() {
        const MENU: &str = include_str!(
            "../../tests/fixtures/claude-limit-menu/claude-limit-menu-2026-12-21-39col.txt"
        );
        let tool = super::ToolKind::Claude;
        let read = |frame: &str| {
            (
                crate::harness_state::classify(frame, tool),
                super::limit_proven(frame, "claude", tool),
            )
        };
        let live = read(MENU);
        assert_eq!(live, (super::HarnessState::Unknown, true));
        assert!(super::may_stop(live, live, super::StopPolicy::Limit));
        assert!(super::may_stop(live, live, super::StopPolicy::Proven));

        let other_title = MENU.replace("What do you want to do?", "Which model should answer?");
        let spinner = include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt")
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!spinner.is_empty());
        let running = format!("{spinner}\n{MENU}");
        let quote = MENU
            .lines()
            .map(|row| format!("⏺ {row}"))
            .collect::<Vec<_>>()
            .join("\n");
        let idle = include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        let quoted = format!("{quote}\n{idle}");
        for frame in [
            other_title.as_str(),
            running.as_str(),
            quoted.as_str(),
            idle,
        ] {
            let unproven = read(frame);
            assert!(!unproven.1, "{frame}");
            assert!(!super::may_stop(live, unproven, super::StopPolicy::Limit));
            assert!(!super::may_stop(unproven, live, super::StopPolicy::Limit));
        }
    }

    #[test]
    fn the_december_answered_limit_proves_a_dispatched_stop_on_both_readings() {
        const FRAME: &str = include_str!(
            "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
        );
        let tool = super::ToolKind::Claude;
        let read = |frame: &str| {
            (
                crate::harness_state::classify(frame, tool),
                super::limit_proven(frame, "claude", tool),
            )
        };
        let live = read(FRAME);
        assert!(live.1, "the positively anchored footer proves the limit");
        assert!(crate::harness_state::auto_continue_armed(FRAME, tool));
        assert!(super::may_stop(live, live, super::StopPolicy::Limit));
        assert!(super::may_stop(live, live, super::StopPolicy::Proven));
        let draft = FRAME.replace("❯\u{a0}\n", "❯ unfinished draft\n");
        let rows: Vec<&str> = FRAME.lines().collect();
        let no_box = rows[7..].join("\n");
        let historical = format!(
            "{}\n{}\n{}",
            rows[7..9].join("\n"),
            rows[..7].join("\n"),
            rows[9..].join("\n")
        );
        let spinner = include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt")
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!spinner.is_empty());
        let rule = "─".repeat(99);
        let running = FRAME.replacen(&rule, &format!("{spinner}\n{rule}"), 1);
        let running_with_work = FRAME.replacen(
            &rule,
            &format!("{spinner}\n  ⎿  preparing response\n{rule}"),
            1,
        );
        for frame in [draft, no_box, historical, running, running_with_work] {
            let unproven = read(&frame);
            assert!(!unproven.1, "{frame}");
            assert!(!super::may_stop(live, unproven, super::StopPolicy::Limit));
            assert!(!super::may_stop(unproven, live, super::StopPolicy::Limit));
        }
    }

    /// The measured cancelled limit wait under a composed title: at rest, and
    /// with the measured mode suffix of a running turn.
    fn unknownframe_cancelled_limit() -> (String, String) {
        let frame = include_str!(
            "../../tests/fixtures/harness-state/claude-limit-cancelled-2.1.296-180x50.txt"
        );
        let mut rows: Vec<_> = frame.lines().map(str::to_owned).collect();
        let at = rows
            .iter()
            .rposition(|row| row.trim() == "❯")
            .expect("prompt");
        let suffix = " Probe title words (Branch 2) ─";
        let width = rows[at + 1].trim_end().chars().count() - suffix.chars().count();
        rows[at - 1] = format!("{}{suffix}", "─".repeat(width));
        let idle = rows.join("\n");
        let mode = rows
            .iter_mut()
            .rfind(|row| row.trim_start().starts_with('⏵'))
            .expect("mode row");
        *mode = format!("{} · esc to interrupt", mode.trim_end());
        (idle, rows.join("\n"))
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_the_titled_cancelled_limit() {
        let (idle, active) = unknownframe_cancelled_limit();
        let proven = |frame: &str| super::limit_proven(frame, "claude", super::ToolKind::Claude);
        assert!(proven(&idle), "{idle}");
        assert!(!proven(&active), "{active}");
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_the_two_read_cancelled_stop() {
        let (idle, active) = unknownframe_cancelled_limit();
        let read = |frame: &str| {
            let tool = super::ToolKind::Claude;
            (
                crate::harness_state::classify(frame, tool),
                super::limit_proven(frame, "claude", tool),
            )
        };
        let (idle, active) = (read(&idle), read(&active));
        for policy in [super::StopPolicy::Limit, super::StopPolicy::Proven] {
            assert!(super::may_stop(idle, idle, policy));
            assert!(!super::may_stop(active, active, policy));
            assert!(!super::may_stop(idle, active, policy));
            assert!(!super::may_stop(active, idle, policy));
        }
    }

    #[test]
    fn unknownframe_the_title_and_counter_reach_the_real_two_read_limit_stop() {
        let frame = include_str!(
            "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
        );
        let mut rows: Vec<_> = frame.lines().map(str::to_owned).collect();
        let at = rows
            .iter()
            .rposition(|row| row.trim() == "❯")
            .expect("prompt");
        let width = rows[at + 1].chars().count();
        let suffix = " Probe title words (Branch 2) ─";
        let title = format!("{}{suffix}", "─".repeat(width - suffix.chars().count()));
        let counter = format!("{:>width$}", "9% until auto-compact", width = width - 2);
        rows[at - 1] = title.clone();
        rows.insert(at - 1, counter.clone());
        let combined = rows.join("\n");
        let tool = super::ToolKind::Claude;
        let read = |frame: &str| {
            (
                crate::harness_state::classify(frame, tool),
                super::limit_proven(frame, "claude", tool),
            )
        };
        let live = read(&combined);
        assert!(crate::watchdog::limit_footer_idle(&combined, "claude"));
        assert!(crate::harness_state::auto_continue_armed(&combined, tool));
        assert!(live.1, "the current limit must prove the stop");
        assert!(super::may_stop(live, live, super::StopPolicy::Limit));

        for bad in [
            combined.replace(&title, &format!("─{title}")),
            combined.replace("❯\u{a0}", "❯\u{a0}draft"),
            combined.replace(&counter, &format!("{counter}\nunknown new output")),
        ] {
            assert_ne!(bad, combined);
            let unproven = read(&bad);
            assert!(!unproven.1, "{bad}");
            assert!(!super::may_stop(live, unproven, super::StopPolicy::Limit));
            assert!(!super::may_stop(unproven, live, super::StopPolicy::Limit));
        }
    }

    fn limitstop_shell_probe(
        clean: bool,
    ) -> (
        crate::tmux::ObservedPaneProbe,
        Option<Vec<crate::procs::Proc>>,
    ) {
        use crate::procs::Proc;
        let mut table = vec![Proc {
            pid: 10,
            ppid: 1,
            comm: "fish".to_owned(),
        }];
        if !clean {
            table.push(Proc {
                pid: 20,
                ppid: 10,
                comm: "startup-hook".to_owned(),
            });
        }
        (
            crate::tmux::ObservedPaneProbe {
                command: "fish".to_owned(),
                pid: Some(10),
            },
            Some(table),
        )
    }

    /// The production wait consumes actual probes/tables through its source,
    /// with a deterministic clock. `None` is a FAILED pane probe, not a child.
    fn limitstop_wait(points: &[(u64, Option<bool>)]) -> (bool, usize, usize) {
        let ticks = std::cell::Cell::new(0);
        let reads = std::cell::Cell::new(0);
        let complete = super::wait_back_at_shell(
            || {
                let at = ticks.get();
                assert!(
                    at < 50,
                    "production wait must stop before a fifty-first poll"
                );
                ticks.set(at + 1);
                std::time::Duration::from_millis(points.get(at).map_or(10_000, |point| point.0))
            },
            || {
                let at = reads.get();
                reads.set(at + 1);
                points
                    .get(at)
                    .and_then(|point| point.1)
                    .map(limitstop_shell_probe)
            },
        );
        (complete, ticks.get(), reads.get())
    }

    #[test]
    fn limitstop_production_wait_resets_after_a_failed_probe() {
        let points = [
            (200, Some(true)),
            (400, None),
            (600, Some(true)),
            (800, Some(true)),
            (1000, Some(true)),
            (1200, Some(true)),
            (1400, Some(true)),
            (1600, Some(true)),
        ];
        assert_eq!(
            limitstop_wait(&points),
            (true, 8, 8),
            "failed probe breaks quiet; production wait consumes one second after fresh clean probe"
        );
    }

    #[test]
    fn limitstop_production_wait_is_bounded_and_does_not_take_the_first_clean_probe() {
        let points: Vec<_> = (1..=super::STOP_POLLS)
            .map(|poll| (u64::from(poll) * 200, Some(poll == 1)))
            .collect();
        assert_eq!(
            limitstop_wait(&points),
            (false, 50, 50),
            "production wait refuses at its ten-second bound despite an early clean poll"
        );
        assert_eq!(points.last().map(|point| point.0), Some(10_000));
    }

    #[test]
    fn limitstop_timeout_advice_keeps_the_other_two_branches() {
        let missing = super::stop_timeout_advice(None);
        assert_eq!(missing.0, "the pane stopped answering");
        assert_eq!(missing.1, "look at the pane before trying again.");
        let (mut probe, _) = limitstop_shell_probe(true);
        probe.command = "worker".to_owned();
        let running = super::stop_timeout_advice(Some(&probe));
        assert_eq!(running.0, "'worker' holds its foreground");
        assert_eq!(
            running.1,
            "look at the pane: the respawn did not leave a shell, so re-running will not help."
        );
    }

    /// Deterministic process-table readings, not sleeps or mocked stop results.
    /// A false item presents a real descendant beneath the fresh fish shell.
    fn limitstop_shell_readings(points: &[(u64, bool)]) -> Vec<(std::time::Duration, bool)> {
        use crate::procs::Proc;
        let probe = crate::tmux::ObservedPaneProbe {
            command: "fish".to_owned(),
            pid: Some(10),
        };
        points
            .iter()
            .map(|&(millis, clean)| {
                let mut table = vec![Proc {
                    pid: 10,
                    ppid: 1,
                    comm: "fish".to_owned(),
                }];
                if !clean {
                    table.push(Proc {
                        pid: 20,
                        ppid: 10,
                        comm: "startup-hook".to_owned(),
                    });
                }
                (
                    std::time::Duration::from_millis(millis),
                    super::pane_back_at_shell(&probe, Some(&table)),
                )
            })
            .collect()
    }

    #[test]
    fn limitstop_a_child_at_the_fourth_probe_resets_the_quiet_window() {
        let readings = limitstop_shell_readings(&[
            (0, true),
            (200, true),
            (400, true),
            (600, false),
            (800, true),
            (1000, true),
            (1200, true),
            (1400, true),
            (1600, true),
            (1800, true),
        ]);
        assert_eq!(
            super::settled(readings),
            Some(9),
            "a startup child at probe four resets quiet; settle only one second after it disappears"
        );
    }

    #[test]
    fn limitstop_quiet_time_is_measured_from_the_first_clean_probe() {
        assert_eq!(
            super::settled(limitstop_shell_readings(&[(0, true), (999, true)])),
            None,
            "999 milliseconds of observed quiet cannot settle the shell"
        );
    }

    #[test]
    fn limitstop_exactly_one_second_of_observed_quiet_settles() {
        assert_eq!(
            super::settled(limitstop_shell_readings(&[
                (0, true),
                (999, true),
                (1000, true)
            ])),
            Some(2),
            "exactly one second of uninterrupted quiet settles the shell"
        );
    }

    #[test]
    fn limitstop_bound_exhaustion_with_a_startup_child_cannot_settle() {
        let points: Vec<_> = (1..=super::STOP_POLLS)
            .map(|poll| (u64::from(poll) * 200, poll == 1))
            .collect();
        assert_eq!(
            super::settled(limitstop_shell_readings(&points)),
            None,
            "the ten-second bound ends without success when startup never becomes quiet"
        );
        let probe = crate::tmux::ObservedPaneProbe {
            command: "fish".to_owned(),
            pid: Some(10),
        };
        assert_eq!(
            super::stop_timeout_advice(Some(&probe)),
            (
                "its shell is back but something still runs under it".to_owned(),
                "re-run the reseat once that finishes."
            ),
            "a timeout keeps the existing actionable refusal"
        );
    }

    // Frozen requirements: #252 + lead-ruling-r1/r1a. Author: keepconv-nav.
    #[cfg(test)]
    mod keepconv_spec {
        use super::super::{Keep, keeps};
        use crate::tool::ToolKind;

        const ID: &str = "22222222-2222-4222-8222-222222222222";
        const FROM: &str = "claude --model opus --effort high";
        const TO: &str = "claude --model sonnet --effort low";

        fn baseline() -> Keep<'static> {
            Keep {
                from_binary: "claude",
                to_binary: "claude",
                tool: ToolKind::Claude,
                id: ID,
                from_home: "/account",
                from_base: "",
                to_home: Some(("/account", None)),
                from_command: Some(FROM),
                to_command: TO,
                same_seat_tier: false,
            }
        }

        #[test]
        fn model_effort_and_both_changes_keep_only_normalized_values() {
            for (from, to) in [
                (FROM, "claude --model sonnet --effort high"),
                (FROM, "claude --model opus --effort low"),
                (FROM, TO),
                (FROM, FROM),
                ("claude --model opus", "claude --model sonnet"),
                (FROM, "claude --model sonnet"),
                ("claude --model opus", TO),
                ("claude --model=opus --effort=high", TO),
            ] {
                let keep = Keep {
                    from_command: Some(from),
                    to_command: to,
                    ..baseline()
                };
                assert!(
                    keeps(&keep),
                    "only model/effort values or presence differ: {from} -> {to}"
                );
            }
        }

        #[test]
        fn third_word_permissions_assignments_and_flag_order_are_not_normalized() {
            for to in [
                "claude --model sonnet --effort low --verbose",
                "claude --model sonnet --effort low --permission-mode bypassPermissions",
                "X=1 claude --model sonnet --effort low",
                "/elsewhere/claude --model sonnet --effort low",
            ] {
                assert!(
                    !keeps(&Keep {
                        to_command: to,
                        ..baseline()
                    }),
                    "extra argv change: {to}"
                );
            }
        }

        #[test]
        fn absent_duplicate_missing_or_unreadable_model_never_keeps() {
            for to in [
                "claude --effort low",
                "claude --model",
                "claude --model= --effort low",
                "claude --model sonnet --model opus --effort low",
                "claude --model sonnet ; echo surprise",
            ] {
                assert!(
                    !keeps(&Keep {
                        to_command: to,
                        ..baseline()
                    }),
                    "unproven model: {to}"
                );
            }
            assert!(!keeps(&Keep {
                from_command: None,
                ..baseline()
            }));
            assert!(!keeps(&Keep {
                from_command: Some("claude --effort high"),
                ..baseline()
            }));
        }

        #[test]
        fn duplicate_unknown_or_environment_effort_is_not_silently_dropped() {
            for to in [
                "claude --model sonnet --effort high --effort low",
                "claude --model sonnet --effort bananas",
                "claude --model sonnet --effort",
                "CLAUDE_CODE_EFFORT_LEVEL=high claude --model sonnet --effort low",
            ] {
                assert!(
                    !keeps(&Keep {
                        to_command: to,
                        ..baseline()
                    }),
                    "unreadable effort: {to}"
                );
            }
        }

        #[test]
        fn conversation_id_uses_resume_grammar_including_opencode_ids() {
            for id in [
                "",
                "pending",
                "../x",
                "id with space",
                "claude:abc",
                "id\nnext",
            ] {
                assert!(!keeps(&Keep { id, ..baseline() }), "unusable id: {id:?}");
            }
            assert!(keeps(&Keep {
                id: "ses_alpha_123",
                ..baseline()
            }));
        }

        /// A bare codex profile names no model, so `keep_commands` never
        /// keeps it: only a tier move onto the seat's own profile and client
        /// keeps on byte-equal commands, and only on byte-equal ones.
        #[test]
        fn a_same_seat_tier_move_keeps_on_byte_equal_model_less_commands() {
            let bare = |same_seat_tier, to_command| Keep {
                from_binary: "codex",
                to_binary: "codex",
                tool: ToolKind::Codex,
                from_command: Some("CODEX_HOME=/account codex"),
                to_command,
                same_seat_tier,
                ..baseline()
            };
            assert!(keeps(&bare(true, "CODEX_HOME=/account codex")));
            assert!(!keeps(&bare(false, "CODEX_HOME=/account codex")));
            assert!(!keeps(&bare(true, "CODEX_HOME=/account codex --yolo")));
        }

        #[test]
        fn binary_and_account_mode_path_and_implicit_base_are_identity() {
            for keep in [
                Keep {
                    from_binary: "",
                    ..baseline()
                },
                Keep {
                    to_binary: "codex",
                    ..baseline()
                },
                Keep {
                    to_home: None,
                    ..baseline()
                },
                Keep {
                    to_home: Some(("/another", None)),
                    ..baseline()
                },
                Keep {
                    from_home: "",
                    ..baseline()
                },
                Keep {
                    from_home: "unknown",
                    ..baseline()
                },
                Keep {
                    from_home: "implicit:/account",
                    from_base: "/base",
                    ..baseline()
                },
                Keep {
                    from_base: "/base",
                    ..baseline()
                },
                Keep {
                    from_home: "implicit:/account",
                    from_base: "/base",
                    to_home: Some(("implicit:/account", Some("/other"))),
                    ..baseline()
                },
            ] {
                assert!(!keeps(&keep), "identity change must not keep");
            }
            assert!(keeps(&Keep {
                from_home: "implicit:/account",
                from_base: "/base",
                to_home: Some(("implicit:/account", Some("/base"))),
                ..baseline()
            }));
        }

        #[test]
        fn codex_measured_model_and_config_pair_effort_keep() {
            let keep = Keep {
                from_binary: "codex",
                to_binary: "codex",
                tool: ToolKind::Codex,
                from_command: Some("codex -m gpt-6-luna -c model_reasoning_effort=high"),
                to_command: "codex -m gpt-6.1-sol -c model_reasoning_effort=medium",
                ..baseline()
            };
            assert!(keeps(&keep));
            assert!(keeps(&Keep {
                to_command: "codex -m gpt-6.1-sol",
                ..keep
            }));
        }

        #[test]
        fn opencode_model_changes_cannot_keep_a_stored_model_other_rows_unmeasured() {
            let keep = Keep {
                from_binary: "opencode",
                to_binary: "opencode",
                tool: ToolKind::OpenCode,
                id: "ses_alpha_123",
                from_command: Some("opencode --model provider/old --agent build"),
                to_command: "opencode --model provider/new --agent build",
                ..baseline()
            };
            assert!(
                !keeps(&keep),
                "V2 resumes the stored model, not the requested one"
            );
            assert!(!keeps(&Keep {
                to_command: "opencode --model provider/new --agent build --variant high",
                ..keep
            }));
            for tool in [
                ToolKind::Gemini,
                ToolKind::Agy,
                ToolKind::Grok,
                ToolKind::Muse,
                ToolKind::Unknown,
            ] {
                assert!(
                    !keeps(&Keep { tool, ..baseline() }),
                    "unmeasured tool {tool:?}"
                );
            }
        }
    }

    // Oracle: docs/internals/reseat.md step 7a — a recorded `agent_bin` that
    // differs from the new binary prints ONE note, a dead pane included; a
    // UUID-grammar id stays behind as a predecessor; nothing else says a word.
    #[test]
    fn only_a_recorded_tool_that_differs_is_noted_and_only_a_uuid_is_named_as_left_behind() {
        const UUID: &str = "11111111-1111-4111-8111-111111111111";
        let note = |from: &str, to: &str, prior: &str| {
            super::tool_change_note("w1", "fake-claude", from, to, prior)
        };
        assert_eq!(note("", "claude", UUID), None, "no recorded tool, no note");
        assert_eq!(
            note("claude", "claude", UUID),
            None,
            "the same tool, no note"
        );
        assert_eq!(
            note("codex", "claude", UUID).as_deref(),
            Some(
                "note: 'w1' records codex and 'fake-claude' runs claude: if this move succeeds it \
                 starts a fresh claude conversation and its recorded conversation \
                 11111111-1111-4111-8111-111111111111 stays behind as a predecessor. ae searches \
                 for no conversation its records do not name; any other stays in its own account."
            )
        );
        for prior in [
            "",
            "pending",
            "ses_123",
            "11111111-1111-4111-8111-11111111111A",
        ] {
            assert_eq!(
                note("codex", "claude", prior).as_deref(),
                Some(
                    "note: 'w1' records codex and 'fake-claude' runs claude: if this move succeeds \
                     it starts a fresh claude conversation. ae searches for no conversation its \
                     records do not name; any other stays in its own account."
                ),
                "{prior:?} is no conversation the note may name"
            );
        }
    }

    // Oracle: `Ended` — Refused means nothing of the seat changed, Failed that
    // something was stopped or written and the move did not finish.
    #[test]
    fn a_refusal_past_the_stop_is_a_failure_only_when_this_move_stopped_the_tool() {
        use super::{CauseClass, Ended, past_the_stop};
        assert_eq!(past_the_stop(true), Ended::Failed);
        assert_eq!(past_the_stop(false), Ended::Refused(CauseClass::Other));
    }

    // Oracle: lead ruling ae-20261117T174812Z-5185c6d4 — a config edit between
    // admit and the dead proof may refuse only after the stop; that refusal says
    // the tool was stopped, the seat still records its old identity, and the
    // remedy is the global config, then relaunch. An untouched seat gets no line.
    #[test]
    fn a_refusal_after_this_move_stopped_the_tool_names_the_stop_and_the_relaunch() {
        let target = crate::seat_relaunch::Target {
            agent: "helper".to_owned(),
            slot: "spawned.0".to_owned(),
            pane: "%3".to_owned(),
            server: crate::inventory::ServerId::Ambient,
        };
        assert_eq!(
            super::stopped_unmoved(true, "cfsession", &target, "p@carry").as_deref(),
            Some(
                "'helper' was stopped in place (pane %3) and still records 'p@carry': nothing \
                 was moved. Repair what the line above names (for a labeled seat, the \
                 session's global [clients] row or the recorded store), then run: ae \
                 @cfsession relaunch helper"
            )
        );
        assert_eq!(
            super::stopped_unmoved(false, "cfsession", &target, "p@carry"),
            None
        );
    }

    // Oracle: docs/internals/reseat.md crash windows and the carry ladder — a
    // marker that cannot be put back changes the next start and is said first;
    // a carry's copy is said to be inert; a plain move adds nothing.
    #[test]
    fn an_uncleared_slot_names_a_lost_marker_first_and_an_inert_copy_otherwise() {
        use super::uncleared_note;
        let lost = " Its start marker could not be put back either, so its next start would \
                    open a NEW conversation beside the one it records.";
        assert_eq!(uncleared_note(true, false), lost);
        assert_eq!(uncleared_note(true, true), lost, "the lost marker wins");
        assert_eq!(
            uncleared_note(false, true),
            " Its start marker is back; the copy already in the other account is inert, since \
             no record names it."
        );
        assert_eq!(uncleared_note(false, false), "");
    }

    // Oracle: `meta::Conversation` — Kept leaves every row; Carried rewrites the
    // store rows to the target account in the same replacement; anything else
    // opens the given id fresh from the move's own instant.
    #[test]
    fn the_seat_move_keeps_carries_with_its_account_or_opens_fresh() {
        use super::{Account, Carried, seat_conversation};
        use crate::meta::Conversation;
        let now = crate::time::Timestamp::from_epoch(1_700_000_000);
        let implicit = Account {
            path: std::path::PathBuf::from("/h/.claude"),
            row: "implicit:/h/.claude".to_owned(),
            base: Some("/h".to_owned()),
        };
        let explicit = Account {
            path: std::path::PathBuf::from("/x/claude"),
            row: "/x/claude".to_owned(),
            base: None,
        };
        let fresh = |conversation: &Conversation<'_>| {
            matches!(
                conversation,
                Conversation::Fresh {
                    id: "new-id",
                    capture_floor: 1_700_000_000
                }
            )
        };
        for account in [None, Some(&implicit)] {
            assert!(matches!(
                seat_conversation(&Carried::Kept, account, "new-id", now),
                Conversation::Kept
            ));
        }
        assert!(matches!(
            seat_conversation(&Carried::Yes, Some(&implicit), "new-id", now),
            Conversation::Carried {
                config_home: "implicit:/h/.claude",
                config_home_base: Some("/h"),
            }
        ));
        let archived = Carried::Archived {
            count: 2,
            dir: std::path::PathBuf::from("/a"),
        };
        assert!(matches!(
            seat_conversation(&archived, Some(&explicit), "new-id", now),
            Conversation::Carried {
                config_home: "/x/claude",
                config_home_base: None,
            }
        ));
        for carried in [Carried::No, Carried::Seeded("why".to_owned())] {
            assert!(fresh(&seat_conversation(
                &carried,
                Some(&implicit),
                "new-id",
                now
            )));
            assert!(fresh(&seat_conversation(&carried, None, "new-id", now)));
        }
        assert!(
            fresh(&seat_conversation(&Carried::Yes, None, "new-id", now)),
            "a carry with no account is spelled as today's fresh move"
        );
    }
}
