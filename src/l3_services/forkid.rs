//! Which conversation a live Claude seat works in. Claude's own answer to its
//! account question makes a copy with an id of its own, and the record ae
//! keeps would still name the conversation before the copy. The record Claude
//! keeps of its running process names the one it works in now, and the rows of
//! a copy name the conversation it came from.

use crate::inventory::ServerId;
use crate::refresh_facts::{only, only_str, parsed};
use crate::store::SourceRead;
use crate::time::Timestamp;
use crate::tool::ToolKind;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};

/// The journal action of a replaced conversation id: the meta keeps only the
/// predecessor list, so the row keeps the old id beside the new one.
pub(crate) const REPLACED: &str = "session-id-replaced";
/// The most a record of a running process may hold; the measured one has 700 bytes.
const RECORD_CAP: u64 = 64 * 1024;
/// The first bytes of a conversation file in which its first row must stand.
const HEAD: u64 = 8 * 1024 * 1024;
/// The most copies of copies ae follows.
const LINKS: usize = 16;

/// The seat's proven tool process: its pid and its birth, as Claude's record
/// spells it on this platform: unix seconds on macOS, and on Linux the clock
/// ticks since boot of `/proc/<pid>/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub born: i64,
}

/// The conversation that `record`, Claude's own record of a running process,
/// names for `process` in `work_dir`. `None` proves nothing: a record of
/// another process, start or directory, or one whose form ae has not measured.
/// `pidDomain` names the form of the start: a UTC date on macOS, digits on Linux.
#[must_use]
pub fn named(record: &[u8], process: Process, work_dir: &Path) -> Option<String> {
    let row = parsed(record)?;
    let start = only_str(&row, "procStart")?;
    let born = match only_str(&row, "pidDomain")? {
        "darwin" => crate::procs::utc_birth(start)?,
        domain if domain.starts_with("linux:") => ticks(start)?,
        _ => return None,
    };
    let id = only_str(&row, "sessionId").filter(|id| crate::archive::is_canonical_uuid(id))?;
    (only(&row, "pid")? == &crate::json::Value::Raw(process.pid.to_string())
        && only_str(&row, "kind") == Some("interactive")
        && only_str(&row, "cwd").map(Path::new) == Some(work_dir)
        && born == process.born)
        .then(|| id.to_owned())
}

/// What the first conversation row of a conversation file says of its origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parent {
    /// It began on its own.
    None,
    /// It is a copy of this conversation.
    Of(String),
    /// The rows read do not say.
    Unclear,
}

/// The origin of the conversation `id`, from `head`, the first rows of its file.
/// Claude writes `forkedFrom` into every conversation row of a copy.
#[must_use]
pub fn parent(id: &str, head: &[u8]) -> Parent {
    let Some(end) = head.iter().rposition(|byte| *byte == b'\n') else {
        return Parent::Unclear;
    };
    for line in head[..end].split(|byte| *byte == b'\n') {
        let Some(row) = parsed(line) else {
            return Parent::Unclear;
        };
        let Some(kind) = only_str(&row, "type") else {
            return Parent::Unclear;
        };
        if !matches!(kind, "user" | "assistant" | "attachment" | "system") {
            continue;
        }
        if only_str(&row, "sessionId") != Some(id) {
            return Parent::Unclear;
        }
        if row.get("forkedFrom").is_none() {
            return Parent::None;
        }
        return only(&row, "forkedFrom")
            .and_then(|from| only_str(from, "sessionId"))
            .filter(|from| crate::archive::is_canonical_uuid(from) && *from != id)
            .map_or(Parent::Unclear, |from| Parent::Of(from.to_owned()));
    }
    Parent::Unclear
}

/// Where the live process works, against the conversation ae records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// In the recorded one.
    Same,
    /// In this copy of it, or in a copy of a copy.
    Moved(String),
    /// In this one, which does not lead back to the recorded one.
    Other(String),
    /// In this one, and ae could not record it or not tell where it began
    /// ([`settle_pane`] alone says so): a stop would lose the one proof of it.
    Unsettled(String),
    /// Nothing proves where.
    Unknown,
}

/// The verdict on a process that names `named`, whose copies are followed back
/// to `recorded` through `parent`.
pub(crate) fn judge(
    recorded: &str,
    named: &str,
    mut parent: impl FnMut(&str) -> Parent,
) -> Verdict {
    if !crate::archive::is_canonical_uuid(recorded) || !crate::archive::is_canonical_uuid(named) {
        return Verdict::Unknown;
    }
    let mut chain = vec![named.to_owned()];
    while chain.last().is_some_and(|last| last != recorded) {
        if chain.len() > LINKS {
            return Verdict::Unknown;
        }
        match parent(chain.last().map_or("", String::as_str)) {
            Parent::None => return Verdict::Other(named.to_owned()),
            Parent::Of(from) if !chain.contains(&from) => chain.push(from),
            Parent::Of(_) | Parent::Unclear => return Verdict::Unknown,
        }
    }
    if chain.len() == 1 {
        Verdict::Same
    } else {
        Verdict::Moved(named.to_owned())
    }
}

/// What the verdict reads of the world around a seat.
pub(crate) trait World {
    /// The tool's process, proven under the seat's pane at this moment.
    fn process(&self) -> Option<Process>;
    /// Claude's record of the process `pid`.
    fn record(&self, pid: u32) -> Option<Vec<u8>>;
    /// The first rows of the file that holds the conversation `id`.
    fn head(&self, id: &str) -> Option<Vec<u8>>;
}

/// The seat as its caller found it. Every field is compared again under the
/// meta lock before anything is published.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seat<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) session_id: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) agent: &'a str,
    pub(crate) launch: &'a str,
    pub(crate) binary: &'a str,
    /// The seat's `config_home` row as it stands in the meta.
    pub(crate) store: &'a str,
    /// The directory [`crate::meta::effective_seat_dir`] names.
    pub(crate) work_dir: &'a Path,
    pub(crate) conversation: &'a str,
}

/// The process and the conversation its record names, read with the same
/// process proven before and after.
fn seen(seat: &Seat<'_>, world: &impl World) -> Option<(Process, String)> {
    let work_dir = crate::doors::canonical_strict_dir(seat.work_dir).ok()?;
    let process = world.process()?;
    let id = named(&world.record(process.pid)?, process, &work_dir)?;
    (world.process()? == process).then_some((process, id))
}

/// The origin of the conversation `id`, as its file in `world` says.
fn origin(world: &impl World, id: &str) -> Parent {
    world
        .head(id)
        .map_or(Parent::Unclear, |head| parent(id, &head))
}

/// Find where the live process of `seat` works, and record a copy it moved to.
/// `Same` also says that another reader recorded that copy first. A copy that
/// could not be recorded is `Unknown`: the caller may not speak of it.
pub(crate) fn settle(seat: &Seat<'_>, world: &impl World) -> Verdict {
    settled(seat, world).map_or(Verdict::Unknown, |(verdict, _)| verdict)
}

/// [`settle`], with the id the process named: on `Same` and `Moved` the one the
/// meta records too. `None` when no process names one.
fn settled(seat: &Seat<'_>, world: &impl World) -> Option<(Verdict, String)> {
    let (process, id) = seen(seat, world)?;
    let mut verdict = judge(seat.conversation, &id, |id| origin(world, id));
    if matches!(verdict, Verdict::Moved(_)) {
        match record(seat, world, process, &id) {
            Some(true) => note(seat, &id),
            Some(false) => verdict = Verdict::Same,
            None => verdict = Verdict::Unknown,
        }
    }
    Some((verdict, id))
}

/// Whether the raw `meta` still describes `seat`, whatever conversation it names.
fn still(seat: &Seat<'_>, meta: &[u8]) -> bool {
    let row = |key: &str| crate::meta::sole_value(meta, &format!("{key}.{}", seat.slot));
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(meta));
    parsed.schema() == Some("2")
        && !seat.launch.is_empty()
        && parsed.session_id() == Some(seat.session_id)
        && row("seat") == Some(seat.agent.as_bytes())
        && row("launch_id") == Some(seat.launch.as_bytes())
        && row("agent_bin") == Some(seat.binary.as_bytes())
        && row("config_home") == Some(seat.store.as_bytes())
        && crate::meta::effective_seat_dir(meta, seat.slot)
            .is_ok_and(|(dir, _)| Path::new(&dir) == seat.work_dir)
}

/// Publish `id` for `seat` while the same process still names it, in one hold
/// of the meta lock: the strict line first, so that no start can take the new
/// id for a fresh one, then the meta with the old id as its newest
/// predecessor, then the proof. `Some(false)` when it is recorded already.
fn record(seat: &Seat<'_>, world: &impl World, process: Process, id: &str) -> Option<bool> {
    let _held = crate::meta::lock(seat.dir).ok()?;
    let text = String::from_utf8(crate::meta::read_bytes(seat.dir).ok()?).ok()?;
    if !still(seat, text.as_bytes()) || seen(seat, world)? != (process, id.to_owned()) {
        return None;
    }
    let key = format!("harness_session.{}", seat.slot);
    let now = crate::meta::sole_value(text.as_bytes(), &key)?;
    if now == id.as_bytes() {
        return Some(false);
    }
    if now != seat.conversation.as_bytes() {
        return None;
    }
    let meta = crate::meta::Meta::parse(&text);
    let priors = meta.harness_session_prior(seat.slot);
    let priors = crate::meta::prior_with(&priors, seat.conversation, seat.binary)?;
    guard(seat, id)?;
    let prior = format!("{}{}", crate::meta::HARNESS_SESSION_PRIOR_PREFIX, seat.slot);
    let next = crate::meta::rewritten(&text, &prior, Some(&priors));
    let next = crate::meta::rewritten(&next, &key, Some(id));
    if let Err(crate::meta::RewriteError::NotWritten(_)) =
        crate::meta::publish_locked(seat.dir, &next)
    {
        return None;
    }
    let start = format!("{}:{}:{}:", seat.slot, seat.launch, process.pid);
    if let Some(proved) = crate::policy::files::proved_start(seat.dir, seat.slot)
        && proved.starts_with(&start)
    {
        let _ = crate::policy::files::captured(seat.dir, seat.slot, &proved, id);
    }
    Some(true)
}

/// Add the strict resume line of `id` and read it back.
fn guard(seat: &Seat<'_>, id: &str) -> Option<()> {
    let next = guarded(seat, id)?;
    let path = crate::run::must_resume_marker(seat.dir, seat.slot);
    crate::meta::publish_beside(seat.dir, &path, &next).ok()?;
    (strict(seat)? == next).then_some(())
}

/// The seat's strict resume record; `None` when it cannot be used.
fn strict(seat: &Seat<'_>) -> Option<Vec<u8>> {
    let path = crate::run::must_resume_marker(seat.dir, seat.slot);
    match crate::store::read_nofollow_capped(&path, crate::run::MUST_RESUME_CAP) {
        Ok(SourceRead::Absent) => Some(Vec::new()),
        Ok(SourceRead::Ready(bytes)) => Some(bytes),
        _ => None,
    }
}

/// The strict record with a line of `id`. A full one gives up only lines of
/// this very launch for conversations its meta no longer names; the line of
/// the recorded one and those of other launches stay, or there is no room.
fn guarded(seat: &Seat<'_>, id: &str) -> Option<Vec<u8>> {
    let cap = usize::try_from(crate::run::MUST_RESUME_CAP).ok()?;
    let line = |id: &str| format!("{id} {}", seat.launch);
    let before = strict(seat)?;
    let mut next = crate::refresh_facts::with_line(&before, &line(id));
    if next.len() > cap {
        let (mine, old) = (format!(" {}", seat.launch), line(seat.conversation));
        let kept: Vec<u8> = before
            .split_inclusive(|byte| *byte == b'\n')
            .filter(|held| !held.trim_ascii_end().ends_with(mine.as_bytes()))
            .flatten()
            .copied()
            .collect();
        let mut held = before.split(|byte| *byte == b'\n');
        let kept = if held.any(|row| row == old.as_bytes()) {
            crate::refresh_facts::with_line(&kept, &old)
        } else {
            kept
        };
        next = crate::refresh_facts::with_line(&kept, &line(id));
    }
    (next.len() <= cap).then_some(next)
}

/// Journal the replaced id. Best effort and after the lock: the row explains a
/// move that is already recorded, and gates nothing.
fn note(seat: &Seat<'_>, id: &str) {
    let summary = format!(
        "{}: recorded {} replaced by {id}; the running tool works in this copy of it",
        seat.slot, seat.conversation
    );
    let _ = crate::store::open(seat.dir).append_event(&crate::tracked::event_line(
        &crate::tracked::EventFields {
            ts: Timestamp::now(),
            actor: "ae",
            action: REPLACED,
            target: seat.agent,
            reference: "",
            actor_slot: "",
            actor_session: "",
            target_slot: seat.slot,
            target_session: "",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: &summary,
            body_file: "",
        },
    ));
}

/// The whole number `digits` spells, as `/proc` prints one.
fn ticks(digits: &str) -> Option<i64> {
    let ticks: i64 = digits.parse().ok()?;
    (ticks > 0 && ticks.to_string() == digits).then_some(ticks)
}

/// Field 22 of a `/proc/<pid>/stat` line, the start of the process in clock
/// ticks since boot. The command name before it can hold blanks and brackets.
fn stat_birth(line: &str) -> Option<i64> {
    let (_, fields) = line.rsplit_once(") ")?;
    ticks(fields.split(' ').nth(19)?)
}

/// The birth of `pid`: clock ticks since boot on Linux, and unix seconds
/// elsewhere. Two births compare on one host only.
fn birth(pid: u32) -> Option<i64> {
    if cfg!(target_os = "linux") {
        let path = PathBuf::from(format!("/proc/{pid}/stat"));
        let Ok(SourceRead::Ready(line)) = crate::store::read_nofollow_capped(&path, 4096) else {
            return None;
        };
        return stat_birth(&String::from_utf8_lossy(&line));
    }
    let (true, printed) = crate::transport::run_ps_utc(&crate::procs::PsArgv::lstart_of(pid))?
    else {
        return None;
    };
    crate::procs::utc_birth(&printed)
}

/// The pid namespace of `pid` on Linux, `pid:[<number>]`.
fn pid_namespace(pid: u32) -> Option<String> {
    let link = std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok()?;
    link.into_os_string().into_string().ok()
}

/// The world around a seat in its pane: the process table and Claude's store.
struct Pane<'a> {
    server: &'a ServerId,
    pane: &'a str,
    /// The session and the agent the pane must still say it belongs to.
    owner: (&'a str, &'a str),
    binary: &'a str,
    store: PathBuf,
    work_dir: PathBuf,
}

impl World for Pane<'_> {
    fn process(&self) -> Option<Process> {
        let owner = crate::transport::observe_pane_owner(self.server, self.pane)?;
        if (owner.session.as_str(), owner.agent.as_str()) != self.owner {
            return None;
        }
        let root = crate::transport::observe_pane_probe(self.server, self.pane)?.pid?;
        let pid = crate::procs::outer_tool(&crate::procs::snapshot()?, root, self.binary).ok()?;
        let born = birth(pid)?;
        Some(Process { pid, born })
    }

    fn record(&self, pid: u32) -> Option<Vec<u8>> {
        let path = self.store.join("sessions").join(format!("{pid}.json"));
        let Ok(SourceRead::Ready(bytes)) = crate::store::read_nofollow_capped(&path, RECORD_CAP)
        else {
            return None;
        };
        // On Linux two namespaces can hold one pid with one start.
        let here = !cfg!(target_os = "linux")
            || pid_namespace(pid).is_some_and(|space| {
                parsed(&bytes)
                    .as_ref()
                    .and_then(|row| only_str(row, "pidDomain"))
                    .is_some_and(|domain| domain.ends_with(&format!(":{space}")))
            });
        here.then_some(bytes)
    }

    fn head(&self, id: &str) -> Option<Vec<u8>> {
        let path = crate::run::conversation_file(ToolKind::Claude, id, &self.store, &self.work_dir)
            .ok()?;
        let file = crate::store::open_regular(&path).ok()?;
        let len = file.metadata().ok()?.len().min(HEAD);
        let mut bytes = vec![0; usize::try_from(len).ok()?];
        file.read_exact_at(&mut bytes, 0).ok()?;
        Some(bytes)
    }
}

/// [`settle`] for the seat in `slot`, read from the session's own records and
/// the pane it runs in. A live conversation that stays unrecorded is named.
pub(crate) fn settle_pane(dir: &Path, server: &ServerId, pane: &str, slot: &str) -> Verdict {
    in_pane(dir, server, pane, slot, |seat, world| {
        match settled(seat, world)? {
            (Verdict::Unknown, id) if id != seat.conversation => Some(Verdict::Unsettled(id)),
            (verdict, _) => Some(verdict),
        }
    })
    .unwrap_or(Verdict::Unknown)
}

/// [`settle_pane`] after a start that resumed `expected`: what may be said of
/// it. The one id that is live and recorded counts by its own line back to
/// `expected`, also when another reader recorded it first.
pub(crate) fn opened_in(
    dir: &Path,
    server: &ServerId,
    (pane, slot): (&str, &str),
    ready: bool,
    expected: &str,
) -> Opened {
    in_pane(dir, server, pane, slot, |seat, world| {
        observed(seat, world, ready, expected)
    })
    .unwrap_or(Opened::Unchecked)
}

/// ONE look: the id that is recorded is the id that is reported.
fn observed(seat: &Seat<'_>, world: &impl World, ready: bool, expected: &str) -> Option<Opened> {
    let (verdict, id) = settled(seat, world)?;
    let verdict = match verdict {
        Verdict::Same | Verdict::Moved(_) => judge(expected, &id, |id| origin(world, id)),
        other => other,
    };
    Some(match verdict {
        Verdict::Same | Verdict::Moved(_) => opened(ready, &verdict),
        _ if ready && id != expected => Opened::Elsewhere(id),
        _ => Opened::Unchecked,
    })
}

/// Whether the live tool proves that it works in the recorded `conversation`,
/// and a copy of it could be recorded: what every key of ae's own answer needs.
pub(crate) fn may_copy(
    dir: &Path,
    server: &ServerId,
    pane: &str,
    slot: &str,
    conversation: &str,
) -> bool {
    in_pane(dir, server, pane, slot, |seat, world| {
        guarded(seat, &"0".repeat(conversation.len()))?;
        (seat.conversation == conversation && seen(seat, world)?.1 == conversation).then_some(())
    })
    .is_some()
}

/// Ask `look` of the Claude seat in `slot`, as the session's meta describes it.
fn in_pane<T>(
    dir: &Path,
    server: &ServerId,
    pane: &str,
    slot: &str,
    look: impl FnOnce(&Seat<'_>, &Pane<'_>) -> Option<T>,
) -> Option<T> {
    let meta = crate::meta::read_bytes(dir).ok()?;
    let row = |key: &str| {
        let value = crate::meta::sole_value(&meta, &format!("{key}.{slot}"))?;
        std::str::from_utf8(value).ok()
    };
    let binary = row("agent_bin")?;
    if ToolKind::from_binary_name(binary) != ToolKind::Claude {
        return None;
    }
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(&meta));
    let (work_dir, _) = crate::meta::effective_seat_dir(&meta, slot).ok()?;
    let work_dir = PathBuf::from(work_dir);
    let store = row("config_home")?;
    let seat = Seat {
        dir,
        session_id: parsed.session_id()?,
        slot,
        agent: row("seat")?,
        launch: row("launch_id")?,
        binary,
        store,
        work_dir: &work_dir,
        conversation: row("harness_session")?,
    };
    let session = std::str::from_utf8(crate::meta::sole_value(&meta, "session")?).ok()?;
    let world = Pane {
        server,
        pane,
        owner: (session, seat.agent),
        binary,
        store: PathBuf::from(store.strip_prefix("implicit:").unwrap_or(store)),
        work_dir: crate::doors::canonical_strict_dir(&work_dir).ok()?,
    };
    look(&seat, &world)
}

/// Whether the id the meta records for `slot` is a copy that [`settle`] put
/// there under the present launch: it alone leaves a strict line of both. A
/// resume that fell back to a fresh conversation leaves none.
pub(crate) fn copy_recorded(dir: &Path, slot: &str) -> bool {
    let meta = crate::meta::read_bytes(dir).unwrap_or_default();
    let row = |key: &str| crate::meta::sole_value(&meta, &format!("{key}.{slot}"));
    let path = crate::run::must_resume_marker(dir, slot);
    let (Some(id), Some(launch), Ok(SourceRead::Ready(held))) = (
        row("harness_session"),
        row("launch_id"),
        crate::store::read_nofollow_capped(&path, crate::run::MUST_RESUME_CAP),
    ) else {
        return false;
    };
    let line = [id, launch].join(&b' ');
    held.split(|byte| *byte == b'\n').any(|row| row == line)
}

/// Whether Claude's record of the process `pid` in `store` names another
/// conversation than `recorded`: the one cheap read that decides whether a
/// cycle asks [`settle_pane`]. It proves nothing itself.
pub(crate) fn differs(store: &Path, pid: u32, recorded: &str) -> bool {
    let path = store.join("sessions").join(format!("{pid}.json"));
    let Ok(SourceRead::Ready(bytes)) = crate::store::read_nofollow_capped(&path, RECORD_CAP) else {
        return false;
    };
    parsed(&bytes)
        .as_ref()
        .and_then(|row| only_str(row, "sessionId"))
        .is_some_and(|id| id != recorded)
}

/// What a command may say of the conversation its start opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Opened {
    /// The one it asked for.
    Expected,
    /// This copy of it.
    Copied(String),
    /// This one, which ae cannot trace to it ([`opened_in`] alone says so).
    Elsewhere(String),
    /// ae could not check.
    Unchecked,
}

/// The report on a start whose tool is `ready` and was `seen` to work there.
/// Claude's record names the recorded id while its question still stands, so
/// a tool that is not ready proves nothing yet.
pub(crate) fn opened(ready: bool, seen: &Verdict) -> Opened {
    match seen {
        Verdict::Same if ready => Opened::Expected,
        Verdict::Moved(id) if ready => Opened::Copied(id.clone()),
        _ => Opened::Unchecked,
    }
}

#[cfg(test)]
pub(crate) mod pane_spec;
#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture writes and reads its own scratch files"
)]
mod tests;
