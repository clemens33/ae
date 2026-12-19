//! `requests --verify <id>`: whether request `id`, as this session holds it,
//! carries the human's own words, read-only and from stored records alone.
//!
//! Two shapes read as `owner ingress`. An ask this session's own chat opened
//! (`ae chat`, Telegram or `ae web`: actor `console:local`, no relay keys,
//! addressed to this session's `session_id`). And a bound relay to this session's
//! `session_id` whose cited ask still sits in the dispatcher's ledger: the
//! dispatcher is the one session holding the `relay_origin` id now, whatever
//! its name; its journal holds exactly one claim of `id` that cites the same
//! ask, and exactly one opening of that ask, human-opened and addressed to the
//! dispatcher; and the words quoted in this session's stored relay equal the
//! words stored there, byte for byte, with the same time. Everything else reads
//! `not owner ingress` with its reason: an attested quote, an interim ruling, a
//! relay of an older ae, an unknown mode, an imported ask, a changed copy, an
//! ask for another session id.
//!
//! [`owner_answers`] runs that one proof over the asks a session's journal holds and
//! lists the owner words in force, for the seat pack. It adds no second proof.
//!
//! Nothing here writes: the journals and bodies are read, never locked.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;

use super::lane::Body;
use crate::events::Event;
use crate::relay::{ATTEMPT, TASK_HEAD, claimed, logical_lines, opening, source_ask};
use crate::seatpack::{OwnerAnswer, OwnerAnswers};
use crate::state::EXIT_FAILED;
use crate::time::Timestamp;
use crate::tracked::{self, Kind};
use crate::{archive, lifecycle, meta, store};

/// What a proven owner ingress says of itself.
pub(crate) struct Proof {
    /// The stored sender of the human's ask.
    origin: String,
    /// The session whose ledger holds the human's ask.
    holding: String,
    /// That session's id.
    pub(crate) holding_uuid: String,
    /// The human's ask there: the proven id itself, or the ask its relay cites.
    pub(crate) source: String,
    /// When the human said it.
    said: Timestamp,
    /// The seat the request is addressed to here.
    target: String,
    /// The words, whole.
    pub(crate) text: String,
}

/// Print the verdict on request `id` held by the session at `dir`: exit 0 for
/// `owner ingress`, [`EXIT_FAILED`] for `not owner ingress`.
///
/// # Errors
///
/// Only a failure to write `out`.
pub fn run(dir: &Path, id: &str, out: &mut impl Write) -> io::Result<u8> {
    match prove(dir, id) {
        Ok(proof) => {
            write!(
                out,
                "owner ingress\norigin: {}\nholding session: {}\ntime: {}\ntarget: {}\ntext:\n{}\n",
                proof.origin, proof.holding, proof.said, proof.target, proof.text
            )?;
            Ok(0)
        }
        Err(refusal) => {
            let line: String = format!("{}; {}", refusal.why, refusal.next.step(id))
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            write!(out, "not owner ingress\nreason: {line}\n")?;
            Ok(EXIT_FAILED)
        }
    }
}

/// Why request `id` is not owner ingress, and the one next step of the role
/// that can get proof. The target seat reads it, so the step names whom that
/// seat asks. Its [`Display`](std::fmt::Display) is the reason alone, for a
/// caller that names its own step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// The failing check, in its own words.
    why: String,
    /// What the target seat can do next.
    next: Next,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// The one next step a refusal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// No stored owner words stand behind the request: the orchestrator binds
    /// the owner's stored ask, or asks the owner once for one.
    Bind,
    /// A relay that an ae older than the relay modes wrote.
    Upgrade,
    /// A bound relay, or its opening here, is damaged or does not match the
    /// stored ask: the orchestrator relays the stored ask again.
    Again,
    /// The orchestrator's own claim of the relay does not read back.
    Status,
    /// The owner's own chat ask here cannot be read whole.
    Resend,
    /// This session's meta names no one usable `session_id`.
    Identity,
    /// This session's own journal cannot be read whole.
    Journal,
}

impl Next {
    /// The step, as the reason line ends it: one clause after the reason. Only
    /// a well-formed request id is printed inside a command: the id comes from
    /// the caller's argument and a journal that may be hostile.
    fn step(self, id: &str) -> String {
        match self {
            Self::Bind => "ask the orchestrator to relay the owner's stored ask with \
                           --owner-input; when no stored ask approves the act, the orchestrator \
                           asks the owner once"
                .to_owned(),
            Self::Upgrade => {
                "ask the orchestrator to relay the owner's stored ask again from an upgraded ae"
                    .to_owned()
            }
            Self::Again => "ask the orchestrator to relay the owner's stored ask again".to_owned(),
            Self::Status if tracked::is_request_id(id) => format!(
                "ask the orchestrator to run relay --status {id}, which reads the relay back and \
                 never resends"
            ),
            Self::Status => "the request id is malformed, so no command names it: ask the \
                             orchestrator to read its relay back with relay --status and the \
                             relay's own request id"
                .to_owned(),
            Self::Resend => "ask the owner to send the words again in ae web, ae app, ae chat or \
                             Telegram"
                .to_owned(),
            Self::Identity => "ask the owner to check that this session's meta file holds exactly \
                               one session_id row, then verify again"
                .to_owned(),
            Self::Journal => "ask the owner to repair the problem the reason names in this \
                              session's events.jsonl, then verify again; a partial last record \
                              that a writer is still finishing needs only a retry"
                .to_owned(),
        }
    }
}

/// A refusal for `why` whose next step is `next`.
fn refuse(next: Next, why: impl Into<String>) -> Refusal {
    Refusal {
        why: why.into(),
        next,
    }
}

/// The step of a refusal made before the relay checks: an opening that still
/// carries a relay origin is a damaged relay, relayed again; any other has no
/// stored owner words behind it.
fn opening_step(events: &[Event], id: &str) -> Next {
    let relayed = events
        .iter()
        .any(|event| event.reference.as_deref() == Some(id) && event.relay_origin.is_some());
    if relayed { Next::Again } else { Next::Bind }
}

/// The journal of the session at `dir`, read strictly and without a lock.
fn journal(dir: &Path) -> Result<Vec<Event>, String> {
    super::snapshot(store::read_source(&store::open(dir).events_path()))
}

/// The one ask opening of `id` among `events`.
fn the_opening<'a>(events: &'a [Event], id: &str) -> Result<&'a Event, String> {
    let mut openings = events.iter().filter(|event| {
        event.action == Kind::Ask.action() && event.reference.as_deref() == Some(id)
    });
    match (openings.next(), openings.next()) {
        (Some(ask), None) => Ok(ask),
        (None, _) => Err(format!("{id} has no ask opening here")),
        (Some(_), Some(_)) => Err(format!("{id} has more than one ask opening here")),
    }
}

/// Why a session that records no usable `session_id` proves nothing.
const NO_SESSION_ID: &str = "this session records no usable session id";

/// An owner answer is in force for strictly fewer seconds than this: seven days.
const FORCE_SECS: i64 = 7 * 86_400;

/// How many owner answers the seat pack lists.
const FORCE_MAX: usize = 8;

/// The owner words in force for the session at `dir` at `now`, for the seat
/// pack: the asks that [`prove`] — the proof `requests --verify` runs — accepts
/// as owner ingress, said strictly under seven days ago and not in the future,
/// the newest eight, newest first. A word that fails the proof is never listed
/// and never marked.
///
/// A session that records no usable `session_id`, or whose own journal cannot
/// be read strictly, answers `Unknown` with the reason `requests --verify`
/// gives, because no proof can run and `none` would claim what nobody read.
///
/// The scan has no proof budget on purpose: a budget that stopped it early
/// would leave the answers behind it unread, and an empty list would then say
/// `none` about asks nobody proved. It proves the candidates newest opening
/// first until [`settled`] or the list ends.
///
/// Every proof judges the one snapshot of the own journal that the candidates
/// came from, and each dispatcher's journal is read once however many relays
/// cite it ([`Holders`]). The parse cost is therefore the own journal plus the
/// distinct dispatcher journals, whatever the number of asks.
///
/// One owner input is listed once: relays that cite the same ask of the same
/// dispatcher prove the same words, and the newest relay that proves holds the
/// place.
pub(crate) fn owner_answers(dir: &Path, now: Timestamp) -> OwnerAnswers {
    let id = meta::session_id_in(dir);
    if id.is_empty() {
        return OwnerAnswers::Unknown(NO_SESSION_ID.to_owned());
    }
    let events = match journal(dir) {
        Ok(events) => events,
        Err(why) => return OwnerAnswers::Unknown(why),
    };
    let own = Own {
        dir,
        id: &id,
        events: &events,
    };
    let mut holders = Holders::default();
    let mut listed = BTreeSet::new();
    OwnerAnswers::Held(scan(candidates(&events, &id, now), now, |ask| {
        let proved = proof(&own, ask, &mut holders).ok()?;
        listed
            .insert((proved.holding_uuid, proved.source))
            .then_some((proved.said, proved.text))
    }))
}

/// Prove `candidates`, newest opening first, until [`settled`] or the list
/// ends, and hold the ones in force at `now`. `proved` answers, for one id, the
/// time and the words of an ask that proves as owner ingress, and `None` for
/// one that does not.
fn scan(
    candidates: Vec<(Timestamp, String)>,
    now: Timestamp,
    mut proved: impl FnMut(&str) -> Option<(Timestamp, String)>,
) -> Vec<OwnerAnswer> {
    let mut held: Vec<OwnerAnswer> = Vec::new();
    for (opened, id) in candidates {
        if settled(&held, opened) {
            break;
        }
        let Some((said, words)) = proved(&id) else {
            continue;
        };
        if in_force(said, now) {
            hold(&mut held, OwnerAnswer { id, said, words });
        }
    }
    held
}

/// The ids of the asks in `events` that could prove as the owner's words of the
/// session whose id is `own`, each with its opening time, newest opening first
/// (a later record first when the times tie), one entry per id.
///
/// Only the cheap facts every owner-ingress shape shares are read here: a
/// console ask addressed to this session id, with an id ae mints, opened less
/// than seven days ago. Whether it IS owner ingress is the proof's to say.
fn candidates(events: &[Event], own: &str, now: Timestamp) -> Vec<(Timestamp, String)> {
    let mut asks: Vec<(Timestamp, usize, &str)> = events
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            event.action == Kind::Ask.action()
                && event.actor == tracked::CONSOLE_SINK
                && event.target_session_id.value() == Some(own)
                && event.ts.seconds_until(now) < FORCE_SECS
        })
        .filter_map(|(at, event)| {
            let id = event.reference.as_deref()?;
            tracked::is_request_id(id).then_some((event.ts, at, id))
        })
        .collect();
    asks.sort_by_key(|&(ts, at, _)| Reverse((ts, at)));
    let mut seen = BTreeSet::new();
    asks.into_iter()
        .filter(|&(_, _, id)| seen.insert(id))
        .map(|(ts, _, id)| (ts, id.to_owned()))
        .collect()
}

/// Whether `said` is in force at `now`: strictly under seven days old, and not
/// said in the future.
fn in_force(said: Timestamp, now: Timestamp) -> bool {
    (0..FORCE_SECS).contains(&said.seconds_until(now))
}

/// Whether no ask opened at or before `next_opening` can still enter `held`:
/// the list is full, and an answer is never said after its ask opened, so the
/// next ask cannot beat the eighth.
fn settled(held: &[OwnerAnswer], next_opening: Timestamp) -> bool {
    held.get(FORCE_MAX - 1)
        .is_some_and(|eighth| next_opening <= eighth.said)
}

/// Put `answer` in `held`, newest first, after every answer said at the same
/// time or later, and keep at most [`FORCE_MAX`].
fn hold(held: &mut Vec<OwnerAnswer>, answer: OwnerAnswer) {
    let at = held.partition_point(|kept| kept.said >= answer.said);
    held.insert(at, answer);
    held.truncate(FORCE_MAX);
}

/// The proof of request `id` as the session at `dir` holds it.
///
/// # Errors
///
/// Why it is not the owner's own words, and the next step.
pub(crate) fn prove(dir: &Path, id: &str) -> Result<Proof, Refusal> {
    let session_id = meta::session_id_in(dir);
    if session_id.is_empty() {
        return Err(refuse(Next::Identity, NO_SESSION_ID));
    }
    let events = journal(dir).map_err(|why| refuse(Next::Journal, why))?;
    let own = Own {
        dir,
        id: &session_id,
        events: &events,
    };
    proof(&own, id, &mut Holders::default())
}

/// The session whose requests are proven: its directory, its `session_id` and
/// its journal, read strictly once for every proof that follows.
struct Own<'a> {
    dir: &'a Path,
    id: &'a str,
    events: &'a [Event],
}

/// The proof of request `id` over the snapshot `own` holds, with the
/// dispatchers `holders` has already read. The checks and their order are the
/// ones [`prove`] makes.
fn proof(own: &Own<'_>, id: &str, holders: &mut Holders) -> Result<Proof, Refusal> {
    let events = own.events;
    let ask = the_opening(events, id).map_err(|why| refuse(opening_step(events, id), why))?;
    if ask.actor != tracked::CONSOLE_SINK {
        return Err(refuse(
            opening_step(events, id),
            format!("{id} was not opened by the console"),
        ));
    }
    if ask.target_session_id.value() != Some(own.id) {
        return Err(refuse(
            opening_step(events, id),
            format!("{id} is not addressed to this session id"),
        ));
    }
    let target = ask.target.clone().unwrap_or_default();
    let Some(origin) = ask.relay_origin.as_deref() else {
        let owner =
            source_ask(own.dir, events, id, own.id).map_err(|why| refuse(Next::Resend, why))?;
        return Ok(Proof {
            origin: owner.origin,
            holding: own
                .dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned(),
            holding_uuid: own.id.to_owned(),
            source: id.to_owned(),
            said: owner.said,
            target,
            text: owner.text,
        });
    };
    if let Some(refusal) = unproven_mode(ask, id) {
        return Err(refusal);
    }
    bound(own, ask, id, origin, holders)
}

/// The refusal of the relay opening `ask` of request `id` by its mode: none
/// for a bound relay, whose words the checks after it prove.
fn unproven_mode(ask: &Event, id: &str) -> Option<Refusal> {
    let (next, why) = match ask.relay_mode.as_deref() {
        Some("bound") => return None,
        Some("attested") => (
            Next::Bind,
            format!(
                "{id} is an attested relay: the orchestrator vouches for its words, and ae stored \
                 none"
            ),
        ),
        Some("interim") => (
            Next::Bind,
            format!(
                "{id} is an interim ruling: the orchestrator's own decision, not the owner's words"
            ),
        ),
        Some(mode) => (
            Next::Bind,
            format!("{id} is a relay in the unknown mode {mode:?}: its words are not proven"),
        ),
        None => (
            Next::Upgrade,
            format!("{id} is a relay of an older ae: no words are proven"),
        ),
    };
    Some(refuse(next, why))
}

/// The proof of the bound relay `id`, whose opening `ask` this session `own`
/// holds and the orchestrator with session id `origin` sent: its copied words
/// must match the ask the dispatcher's ledger stores. The dispatcher comes from
/// `holders`, which reads it at the first relay that gets this far.
fn bound(
    own: &Own<'_>,
    ask: &Event,
    id: &str,
    origin: &str,
    holders: &mut Holders,
) -> Result<Proof, Refusal> {
    let (dir, events) = (own.dir, own.events);
    let target = ask.target.clone().unwrap_or_default();
    let Some(cited) = ask.owner_input.as_deref().filter(|cited| !cited.is_empty()) else {
        return Err(refuse(
            Next::Again,
            format!("{id} is a bound relay that cites no ask"),
        ));
    };
    let (copy_id, copy_time, copy_words) = match super::relay_body(dir, ask) {
        Body::Whole(sections) => {
            owner_section(&sections).map_err(|why| refuse(Next::Again, why))?
        }
        gap => {
            return Err(refuse(
                Next::Again,
                format!(
                    "the relay cannot be read whole ({})",
                    super::lane::body_gap(&gap).unwrap_or_default()
                ),
            ));
        }
    };
    if copy_id != cited {
        return Err(refuse(
            Next::Again,
            format!("the relay's words cite {copy_id}, not {cited}"),
        ));
    }
    let holder = holders.of(dir, origin)?;
    let held = holder.events.as_slice();
    let claim = claimed(held, id, origin).map_err(|why| refuse(Next::Status, why))?;
    // `claimed` proved exactly one attempt of `id`: it must be a bound one
    // citing this ask, not a quote or an interim ruling that reuses the id.
    let bound_claim = held
        .iter()
        .filter(|event| event.action == ATTEMPT && event.reference.as_deref() == Some(id))
        .any(|event| {
            event.relay_mode.as_deref() == Some("bound")
                && event.owner_input.as_deref() == Some(cited)
        });
    if !bound_claim {
        return Err(refuse(
            Next::Again,
            format!("the dispatcher's claim of {id} is not a bound relay citing {cited}"),
        ));
    }
    if claim.target_uuid != own.id {
        return Err(refuse(
            Next::Again,
            format!("the dispatcher claimed {id} for another session id"),
        ));
    }
    let claimed_opening =
        opening(events, id, origin, &claim).map_err(|why| refuse(Next::Again, why))?;
    if claimed_opening.is_none() {
        return Err(refuse(
            Next::Again,
            format!("{id} is not the claimed relay's opening"),
        ));
    }
    let source = source_ask(&holder.dir, held, cited, origin)
        .map_err(|why| refuse(Next::Bind, format!("the dispatcher's ledger: {why}")))?;
    if source.text != copy_words {
        return Err(refuse(
            Next::Again,
            "the relay's quoted words differ from the stored ask",
        ));
    }
    if source.said.to_string() != copy_time {
        return Err(refuse(
            Next::Again,
            "the relay's time differs from the stored ask",
        ));
    }
    Ok(Proof {
        origin: source.origin,
        holding: holder.name.clone(),
        holding_uuid: archive::canonical_uuid(origin),
        source: cited.to_owned(),
        said: source.said,
        target,
        text: source.text,
    })
}

/// The dispatcher of a relay: the one session that holds its origin now, with
/// its journal read strictly once.
struct Holder {
    /// The session's name.
    name: String,
    /// Its directory.
    dir: std::path::PathBuf,
    /// Its journal.
    events: Vec<Event>,
}

/// The dispatchers one build of owner answers has met, by canonical origin.
/// Each is looked up and read once, however many relays cite it. A failure is
/// kept as the refusal it gave, so each relay that cites that origin refuses
/// as it would alone and the damage never reaches another origin's relays.
#[derive(Default)]
struct Holders(BTreeMap<String, Result<Holder, Refusal>>);

impl Holders {
    /// The dispatcher of `origin` for the session at `dir`, read at the first
    /// call that names it.
    fn of(&mut self, dir: &Path, origin: &str) -> Result<&Holder, Refusal> {
        self.0
            .entry(archive::canonical_uuid(origin))
            .or_insert_with_key(|key| read_holder(dir, key))
            .as_ref()
            .map_err(Refusal::clone)
    }
}

/// The dispatcher of the canonical session id `origin` and its journal, or the
/// refusal that each relay citing it gets.
fn read_holder(dir: &Path, origin: &str) -> Result<Holder, Refusal> {
    let (name, holder_dir) = dispatcher(dir, origin).map_err(|why| refuse(Next::Again, why))?;
    let events = journal(&holder_dir)
        .map_err(|why| refuse(Next::Status, format!("the dispatcher's journal: {why}")))?;
    Ok(Holder {
        name,
        dir: holder_dir,
        events,
    })
}

/// The one session whose meta records `origin` now, by name and directory.
fn dispatcher(dir: &Path, origin: &str) -> Result<(String, std::path::PathBuf), String> {
    let origin = archive::canonical_uuid(origin);
    if origin.is_empty() {
        return Err("the relay origin is not a session id".to_owned());
    }
    let root = dir
        .parent()
        .and_then(Path::parent)
        .ok_or("the session root could not be resolved")?;
    let names = lifecycle::sessions_with_id(root, &origin)
        .map_err(|why| format!("cannot enumerate sessions to find the dispatcher ({why})"))?;
    let [name] = names.as_slice() else {
        return Err(format!(
            "{} sessions hold the dispatcher's session id, not one",
            names.len()
        ));
    };
    Ok((name.clone(), lifecycle::sessions_dir(root).join(name)))
}

/// The owner section of a relay's `sections`: the ask id it cites, the time it
/// names, and the quoted words with their separators restored. The section is
/// exactly what ae renders for a bound relay; anything else is refused.
fn owner_section(sections: &str) -> Result<(String, String, String), String> {
    const HEAD: &str = "OWNER'S WORDS (owner input ";
    const MID: &str = ", stored by ae; said ";
    let refuse = |why: &str| Err(format!("the relay's owner section is not ae's own: {why}"));
    let mut lines = logical_lines(sections).into_iter();
    let (first, separator) = lines.next().unwrap_or(("", ""));
    let Some(inner) = first
        .strip_prefix(HEAD)
        .and_then(|rest| rest.strip_suffix("):"))
    else {
        return refuse("no bound header");
    };
    let Some((cited, said)) = inner.split_once(MID) else {
        return refuse("no bound header");
    };
    if separator != "\n" {
        return refuse("the header ends oddly");
    }
    let mut quoted: Vec<(&str, &str)> = Vec::new();
    let mut task = None;
    for (line, separator) in lines {
        if let Some(words) = line.strip_prefix("> ") {
            quoted.push((words, separator));
        } else {
            task = Some((line, separator));
            break;
        }
    }
    if quoted.is_empty() || task.map(|(line, _)| line) != Some(TASK_HEAD) {
        return refuse("no quoted words before TASK");
    }
    // The last quoted line's separator is the LF ae writes before TASK, not
    // part of the words.
    let mut words = String::new();
    let last = quoted.len() - 1;
    for (at, (line, separator)) in quoted.into_iter().enumerate() {
        words.push_str(line);
        if at < last {
            words.push_str(separator);
        } else if separator != "\n" {
            return refuse("the quote does not end at TASK");
        }
    }
    Ok((cited.to_owned(), said.to_owned(), words))
}

#[cfg(test)]
#[allow(
    clippy::similar_names,
    reason = "the frozen spec keeps the bytes ownerperf-rev froze: one pedantic finding that rust-lint raised at line 201 (`sid` beside `said`)"
)]
#[path = "relay_verify/ownerperf_spec.rs"]
mod ownerperf_spec;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        FORCE_MAX, FORCE_SECS, Next, candidates, hold, in_force, opening_step, owner_answers,
        owner_section, prove, run, scan, settled,
    };
    use crate::relay::{OwnerAsk, parse, sections};
    use crate::seatpack::{OwnerAnswer, OwnerAnswers};
    use crate::time::Timestamp;

    /// The bound owner section ae renders for `text`, as one relay carries it.
    fn rendered(text: &str, said: &str) -> String {
        let args: Vec<String> = [
            "t",
            "--owner-input",
            "ae-20261119T120000Z-0000abcd",
            "--task",
            "go",
        ]
        .map(str::to_owned)
        .into();
        let parsed = parse(&args).expect("bound argv");
        let ask = OwnerAsk {
            said: Timestamp::parse(said).expect("time"),
            text: text.to_owned(),
            origin: crate::tracked::CONSOLE_SINK.to_owned(),
        };
        sections(&parsed, Some(&ask))
    }

    #[test]
    fn the_owner_section_gives_back_the_stored_words_whatever_their_line_ends() {
        let said = "2026-11-19T10:15:23Z";
        for text in [
            "",
            "a",
            "a\nb",
            "a\rb",
            "a\r\nb",
            "a\n",
            "a\r",
            "a\r\n",
            "\n\n",
            "a\n\r\nb\r",
            "> quoted",
            "TASK (orchestrator's statement; no human authority):",
        ] {
            let (id, time, words) = owner_section(&rendered(text, said))
                .unwrap_or_else(|why| panic!("{text:?} read back as {why}"));
            assert_eq!(id, "ae-20261119T120000Z-0000abcd");
            assert_eq!(time, said);
            assert_eq!(words, text, "the quoted words are the stored words");
        }
    }

    #[test]
    fn an_owner_section_ae_did_not_render_reads_as_not_proven() {
        let ok = rendered("a", "2026-11-19T10:15:23Z");
        for changed in [
            ok.replacen(
                "OWNER'S WORDS (owner input",
                "OWNER'S WORDS (attested by",
                1,
            ),
            ok.replacen("\n> a", "\na", 1),
            ok.replacen("\nTASK", "\ntask", 1),
            ok.replacen("):\n", "):\r\n", 1),
            "go".to_owned(),
        ] {
            assert!(owner_section(&changed).is_err(), "{changed:?}");
        }
    }

    /// A refusal names `relay --status` with the id only when the id is one
    /// the minter can mint: the id reaches the step from the caller's argument
    /// and from a journal that may be hostile, and the seat may run what the
    /// step names.
    #[test]
    fn a_status_step_names_only_a_well_formed_request_id_in_its_command() {
        let valid = "ae-20261119T120000Z-0000abcd";
        let step = Next::Status.step(valid);
        assert!(step.contains(&format!("relay --status {valid},")), "{step}");
        for hostile in [
            "ae-x; rm -rf ~",
            "ae-20261119T120000Z-0000ABCD",
            "$(touch pwned)",
            "ae-20261119T120000Z-0000abcd --task merge",
        ] {
            let step = Next::Status.step(hostile);
            assert!(step.contains("relay --status"), "{step}");
            assert!(step.contains("malformed"), "{step}");
            assert!(!step.contains(hostile), "{step}");
        }
        assert!(Next::Status.step("").contains("malformed"));
    }

    /// A session whose meta names no usable `session_id` refuses on one
    /// reason line that tells the owner which row to check before a retry.
    #[test]
    fn a_session_without_an_id_tells_the_owner_which_row_to_check() {
        let dir = Path::new("/nonexistent/ae-relay-verify-no-session");
        let mut out = Vec::new();
        let code = run(dir, "ae-20261119T120000Z-0000abcd", &mut out).expect("write");
        assert_eq!(code, crate::state::EXIT_FAILED);
        let out = String::from_utf8(out).expect("text");
        let mut lines = out.lines();
        assert_eq!(lines.next(), Some("not owner ingress"), "{out}");
        let reason = lines.next().expect("reason line");
        assert!(lines.next().is_none(), "one reason line: {out}");
        assert!(
            reason.starts_with("reason: this session records no usable session id; "),
            "{reason}"
        );
        assert!(reason.contains("meta file"), "{reason}");
        assert!(reason.contains("exactly one session_id row"), "{reason}");
        assert!(reason.contains("verify again"), "{reason}");
    }

    /// The instant every owner-answer fixture is judged against.
    const NOW: i64 = 1_800_000_000;

    fn at(age: i64) -> Timestamp {
        Timestamp::from_epoch(NOW - age)
    }

    /// A session whose meta names no usable `session_id` has no proof to run,
    /// so its owner answers are `unknown` with the reason `requests --verify`
    /// gives, never `none`: `none` would claim a store that nobody read.
    #[test]
    fn a_session_without_an_id_has_unknown_owner_answers_never_none() {
        let dir = Path::new("/nonexistent/ae-relay-verify-no-session");
        let id = "ae-20261119T120000Z-0000abcd";
        let reason = prove(dir, id).err().expect("no session id").to_string();
        assert_eq!(reason, "this session records no usable session id");
        assert_eq!(
            owner_answers(dir, at(0)),
            OwnerAnswers::Unknown(reason),
            "the pack and the verdict give one reason"
        );
    }

    #[test]
    fn an_answer_is_in_force_for_strictly_under_seven_days_and_never_in_the_future() {
        assert!(in_force(at(0), at(0)), "said this instant");
        assert!(in_force(at(FORCE_SECS - 1), at(0)), "a second inside");
        assert!(!in_force(at(FORCE_SECS), at(0)), "exactly seven days");
        assert!(!in_force(at(FORCE_SECS + 1), at(0)), "older");
        assert!(!in_force(at(-1), at(0)), "a second in the future");
        assert!(!in_force(at(-FORCE_SECS), at(0)), "far in the future");
    }

    fn held_at(id: &str, age: i64) -> OwnerAnswer {
        OwnerAnswer {
            id: id.to_owned(),
            said: at(age),
            words: String::new(),
        }
    }

    #[test]
    fn a_list_keeps_the_newest_eight_in_order_and_a_tie_keeps_the_scan_order() {
        let mut held = Vec::new();
        for (id, age) in [("a", 50), ("b", 10), ("c", 30), ("d", 10), ("e", 20)] {
            hold(&mut held, held_at(id, age));
        }
        let ids: Vec<&str> = held.iter().map(|answer| answer.id.as_str()).collect();
        assert_eq!(
            ids,
            ["b", "d", "e", "c", "a"],
            "newest first, ties as scanned"
        );
        for n in 0..FORCE_MAX {
            hold(
                &mut held,
                held_at(&format!("n{n}"), 100 + i64::try_from(n).unwrap_or(0)),
            );
        }
        assert_eq!(held.len(), FORCE_MAX, "never more than eight");
        assert_eq!(held[0].id, "b");
        assert!(
            held.iter().all(|answer| answer.id != "n7"),
            "the oldest went"
        );
    }

    #[test]
    fn a_full_list_settles_for_an_ask_no_newer_than_its_eighth_answer() {
        let mut held = Vec::new();
        for n in 0..FORCE_MAX {
            assert!(!settled(&held, at(0)), "{n} answers are not a full list");
            hold(&mut held, held_at("x", 100 + i64::try_from(n).unwrap_or(0)));
        }
        let eighth = held[FORCE_MAX - 1].said;
        assert_eq!(eighth, at(107));
        assert!(
            settled(&held, eighth),
            "opened exactly when the eighth was said"
        );
        assert!(settled(&held, at(108)), "opened before it");
        assert!(
            !settled(&held, at(106)),
            "opened after it can still be newer"
        );
    }

    /// The id whose last eight hex digits are `n`.
    fn scan_id(n: u32) -> String {
        format!("ae-20261219T120000Z-{n:08x}")
    }

    /// The `n` of an id that [`scan_id`] made.
    fn scan_n(id: &str) -> u32 {
        u32::from_str_radix(&id[id.len() - 8..], 16).unwrap_or(0)
    }

    /// A scan has no proof budget: answers behind any number of asks that fail
    /// the proof are still found, so an empty list never says `none` about
    /// asks that nobody proved.
    #[test]
    fn a_scan_proves_every_candidate_until_settled_and_finds_an_answer_behind_many_failures() {
        let mut candidates: Vec<(Timestamp, String)> =
            (1..=200).map(|n| (at(i64::from(n)), scan_id(n))).collect();
        candidates.push((at(500), scan_id(500)));
        let mut asked = 0_usize;
        let held = scan(candidates, at(0), |id| {
            asked += 1;
            (scan_n(id) == 500).then(|| (at(500), "old words".to_owned()))
        });
        assert_eq!(asked, 201, "every candidate was proven");
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].id, scan_id(500));
        assert_eq!(held[0].words, "old words");
    }

    #[test]
    fn a_scan_stops_when_no_later_ask_can_beat_the_eighth_answer() {
        let candidates: Vec<(Timestamp, String)> = (1..=12)
            .map(|n| (at(i64::from(n) * 10), scan_id(n * 10)))
            .collect();
        let mut asked = Vec::new();
        let held = scan(candidates, at(0), |id| {
            asked.push(scan_n(id));
            Some((at(i64::from(scan_n(id))), "w".to_owned()))
        });
        assert_eq!(asked, [10, 20, 30, 40, 50, 60, 70, 80], "no ninth proof");
        let ids: Vec<u32> = held.iter().map(|answer| scan_n(&answer.id)).collect();
        assert_eq!(ids, [10, 20, 30, 40, 50, 60, 70, 80]);
    }

    #[test]
    fn a_scan_lists_by_the_time_said_and_leaves_out_what_is_not_in_force() {
        // A relay opened 100 s ago that quotes an owner ask said 300 s ago, and
        // an own-chat ask opened and said 200 s ago: the chat ask is newer.
        let candidates = vec![
            (at(100), scan_id(1)),
            (at(150), scan_id(2)),
            (at(200), scan_id(3)),
            (at(250), scan_id(4)),
        ];
        let held = scan(candidates, at(0), |id| match scan_n(id) {
            1 => Some((at(300), "relay".to_owned())),
            2 => Some((at(-1), "future".to_owned())),
            3 => Some((at(200), "chat".to_owned())),
            _ => Some((at(FORCE_SECS), "a week old".to_owned())),
        });
        let ids: Vec<u32> = held.iter().map(|answer| scan_n(&answer.id)).collect();
        assert_eq!(ids, [3, 1], "newest said first; future and week-old out");
    }

    /// One journal line: an `action` record of request `id` by `actor`, opened
    /// `age` seconds before `NOW`, addressed to session id `to` when it has one.
    fn line(action: &str, actor: &str, to: Option<&str>, id: &str, age: i64) -> String {
        let routed = to.map_or_else(String::new, |sid| {
            format!(r#","target_session_id":"{sid}""#)
        });
        format!(
            r#"{{"ts":"{}","actor":"{actor}","action":"{action}","target":"lead","ref":"{id}"{routed}}}"#,
            at(age)
        )
    }

    #[test]
    fn candidates_are_the_recent_console_asks_of_this_session_newest_first_once_each() {
        let own = "01900000-0000-4000-8000-000000000001";
        let other = "01900000-0000-4000-8000-000000000002";
        let id = |n: u32| format!("ae-20261219T120000Z-{n:08x}");
        let lines = [
            line("ask", "console:local", Some(own), &id(1), 500),
            line("ask", "console:local", Some(own), &id(2), 100),
            line("ask", "console:local", Some(own), &id(3), 100),
            line("ask", "console:local", Some(own), &id(1), 400),
            line("review", "console:local", Some(own), &id(4), 10),
            line("ask", "lead", Some(own), &id(5), 10),
            line("ask", "console:local", Some(other), &id(6), 10),
            line("ask", "console:local", None, &id(7), 10),
            line("ask", "console:local", Some(own), "ae-x; rm -rf ~", 10),
            line("ask", "console:local", Some(own), &id(8), FORCE_SECS + 5),
            line("ask", "console:local", Some(own), &id(10), FORCE_SECS),
            line("ask", "console:local", Some(own), &id(9), FORCE_SECS - 5),
        ];
        let events: Vec<crate::events::Event> = lines
            .iter()
            .map(|text| crate::events::Event::parse_line(text).expect("fixture line"))
            .collect();
        let found = candidates(&events, own, at(0));
        let want = [
            (at(100), id(3)),
            (at(100), id(2)),
            (at(400), id(1)),
            (at(FORCE_SECS - 5), id(9)),
        ];
        assert_eq!(
            found, want,
            "a later record first on a tie, the newer opening of a repeated id"
        );
    }

    #[test]
    fn a_future_opening_is_still_a_candidate_for_the_proof_to_judge() {
        let own = "01900000-0000-4000-8000-000000000001";
        let id = "ae-20261219T120000Z-0000000a";
        let events = [crate::events::Event::parse_line(&line(
            "ask",
            "console:local",
            Some(own),
            id,
            -3_600,
        ))
        .expect("fixture line")];
        assert_eq!(
            candidates(&events, own, at(0)),
            [(at(-3_600), id.to_owned())]
        );
    }

    #[test]
    fn a_refusal_displays_its_reason_alone_for_a_caller_that_names_its_own_step() {
        let dir = Path::new("/nonexistent/ae-relay-verify-no-session");
        let id = "ae-20261119T120000Z-0000abcd";
        let mut out = Vec::new();
        run(dir, id, &mut out).expect("write");
        let out = String::from_utf8(out).expect("text");
        let (reason, step) = out
            .lines()
            .nth(1)
            .and_then(|line| line.strip_prefix("reason: "))
            .and_then(|line| line.split_once("; "))
            .expect("a reason and a step");
        let refusal = prove(dir, id).err().expect("no session id proves nothing");
        let shown = refusal.to_string();
        assert_eq!(shown, reason, "the restart path quotes the reason alone");
        assert!(!shown.contains(step), "{shown}");
    }

    /// One journal record for request `reference`, with a relay origin when
    /// `relayed`.
    fn record(action: &str, reference: &str, relayed: bool) -> crate::events::Event {
        let origin = if relayed {
            r#","relay_origin":"00000000-0000-4000-8000-000000000001","relay_mode":"bound""#
        } else {
            ""
        };
        crate::events::Event::parse_line(&format!(
            r#"{{"ts":"2023-11-14T23:00:00Z","actor":"console:local","action":"{action}","target":"lead","ref":"{reference}"{origin}}}"#
        ))
        .expect("fixture record")
    }

    /// A refusal before the relay checks sends the orchestrator to relay again
    /// only when a record of that same request still carries a relay origin.
    /// A plain chat ask, or another request's relay, keeps the bind step.
    #[test]
    fn only_a_relay_record_of_the_same_request_makes_a_broken_opening_a_relay_again() {
        let id = "ae-20261119T120000Z-0000abcd";
        let other = "ae-20261119T120000Z-0000beef";
        for (events, next, why) in [
            (
                vec![record("ask", id, true)],
                Next::Again,
                "its own relay opening",
            ),
            (
                vec![record("reply", id, true)],
                Next::Again,
                "a relay record of it",
            ),
            (
                vec![record("ask", id, false)],
                Next::Bind,
                "a plain chat ask",
            ),
            (
                vec![record("ask", id, false), record("ask", other, true)],
                Next::Bind,
                "another request's relay",
            ),
            (
                vec![record("ask", other, true)],
                Next::Bind,
                "no record of it",
            ),
            (Vec::new(), Next::Bind, "an empty journal"),
        ] {
            assert_eq!(opening_step(&events, id), next, "{why}");
        }
    }
}
