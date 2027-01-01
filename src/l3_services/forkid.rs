//! Which conversation a live seat works in. Codex names it in the pane title.
//! Claude's account question makes a copy with an id of its own. Its process
//! record names it, and its rows name the conversation it came from.

use crate::inventory::ServerId;
use crate::refresh_facts::{only, only_str, parsed, strict_record, with_line};
use crate::store::SourceRead;
use crate::time::Timestamp;
use crate::tool::ToolKind;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};

/// The journal action of a replaced conversation id.
pub(crate) const REPLACED: &str = "session-id-replaced";
/// The most a record of a running process may hold; the measured one has 700 bytes.
const RECORD_CAP: u64 = 64 * 1024;
/// The first bytes of a conversation file in which its first row must stand.
const HEAD: u64 = 8 * 1024 * 1024;
/// The most copies of copies ae follows.
const LINKS: usize = 16;

/// The seat's proven tool process. `born` is unix seconds on macOS, and on
/// Linux the clock ticks since boot of `/proc/<pid>/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub born: i64,
}

/// The conversation that Claude's `record` names for `process` in `work_dir`.
/// `None` proves nothing: another process, start or directory, or a form ae has
/// not measured. `pidDomain` tells a UTC date (macOS) from digits (Linux).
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

/// What a conversation file says of its origin.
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
    let origin = || {
        let end = head.iter().rposition(|byte| *byte == b'\n')?;
        for line in head[..end].split(|byte| *byte == b'\n') {
            let row = parsed(line)?;
            let kind = only_str(&row, "type")?;
            if !matches!(kind, "user" | "assistant" | "attachment" | "system") {
                continue;
            }
            if only_str(&row, "sessionId")? != id {
                return None;
            }
            if row.get("forkedFrom").is_none() {
                return Some(Parent::None);
            }
            let from = only_str(only(&row, "forkedFrom")?, "sessionId")?;
            let copy = crate::archive::is_canonical_uuid(from) && from != id;
            return copy.then(|| Parent::Of(from.to_owned()));
        }
        None
    };
    origin().unwrap_or(Parent::Unclear)
}

/// Where the live process works, against the conversation ae records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    Same,
    /// In this copy of the recorded one, or in a copy of a copy.
    Moved(String),
    /// In this one, which does not lead back to the recorded one.
    Other(String),
    /// In this one, unrecorded ([`settle_pane`]): a stop loses the one proof.
    Unsettled(String),
    Unknown,
}

impl Verdict {
    /// Why a refresh may not end this tool: it resumes the recorded conversation.
    pub(crate) fn unproven(&self) -> Option<String> {
        match self {
            Self::Same | Self::Moved(_) => None,
            Self::Other(id) => Some(format!(
                "it works in conversation {id}, which is no copy of the recorded one; a refresh would resume the recorded one and leave that work"
            )),
            Self::Unsettled(id) => Some(format!(
                "it works in conversation {id}, and ae could not prove or record it as a copy of the recorded one; try again in a few seconds"
            )),
            Self::Unknown => Some(
                "ae could not check which conversation it works in, and a refresh could leave newer work; try again in a few seconds, or let it save its state and compact it by hand"
                    .to_owned(),
            ),
        }
    }
}

/// The verdict on a process in `named`, followed back to `recorded`.
pub(crate) fn judge(
    recorded: &str,
    named: &str,
    mut parent: impl FnMut(&str) -> Parent,
) -> Verdict {
    if !crate::archive::is_canonical_uuid(recorded) || !crate::archive::is_canonical_uuid(named) {
        return Verdict::Unknown;
    }
    if recorded == named {
        return Verdict::Same;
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
    Verdict::Moved(named.to_owned())
}

/// What the verdict reads of the world around a seat.
pub(crate) trait World {
    /// The tool's process, proven under the seat's pane at this moment.
    fn process(&self) -> Option<Process>;
    fn record(&self, pid: u32) -> Option<Vec<u8>>;
    /// The first rows of the conversation `id`.
    fn head(&self, id: &str) -> Option<Vec<u8>>;
    fn user_chat(&self, _old: &str) -> Option<String> {
        None
    }
}

/// The seat as its caller found it, compared again under the meta lock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seat<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) session_id: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) agent: &'a str,
    pub(crate) launch: &'a str,
    pub(crate) binary: &'a str,
    pub(crate) store: &'a str,
    pub(crate) work_dir: &'a Path,
    pub(crate) conversation: &'a str,
}

/// The process, proven before and after, and the conversation it names.
fn seen(seat: &Seat<'_>, world: &impl World) -> Option<(Process, String)> {
    let work_dir = crate::doors::canonical_strict_dir(seat.work_dir).ok()?;
    let process = world.process()?;
    let id = if ToolKind::from_binary_name(seat.binary) == ToolKind::queued() {
        world.user_chat(seat.conversation)?
    } else {
        named(&world.record(process.pid)?, process, &work_dir)?
    };
    (world.process()? == process).then_some((process, id))
}

fn origin(world: &impl World, id: &str) -> Parent {
    world
        .head(id)
        .map_or(Parent::Unclear, |head| parent(id, &head))
}

/// Where the live process of `seat` works, with the id it names; a copy it
/// moved to is recorded. On `Same` and `Moved` the meta records that id, also
/// when another reader was first. A copy that could not be recorded is `Unknown`.
fn settled(seat: &Seat<'_>, world: &impl World) -> Option<(Verdict, String)> {
    let (process, id) = seen(seat, world)?;
    let mut verdict = if ToolKind::from_binary_name(seat.binary) == ToolKind::queued() {
        Verdict::Moved(id.clone())
    } else {
        judge(seat.conversation, &id, |id| origin(world, id))
    };
    if matches!(verdict, Verdict::Moved(_)) {
        match record(seat, world, process, &id) {
            Some(true) => {
                let (slot, old) = (seat.slot, seat.conversation);
                let why = if ToolKind::from_binary_name(seat.binary) == ToolKind::queued() {
                    "the title names this chat"
                } else {
                    "the running tool works in this copy of it"
                };
                let summary = format!("{slot}: recorded {old} replaced by {id}; {why}");
                note(seat.dir, (slot, seat.agent), &summary);
            }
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

/// Publish `id` while the same process still names it, under the meta lock: the
/// strict line first, so that no start takes the new id for a fresh one, then
/// the meta, then the proof. `Some(false)` when it is recorded already.
fn record(seat: &Seat<'_>, world: &impl World, process: Process, id: &str) -> Option<bool> {
    let codex = ToolKind::from_binary_name(seat.binary) == ToolKind::queued();
    let taken = |row: &crate::meta::RosterEntry| {
        row.slot != seat.slot && row.harness_session.as_deref() == Some(id)
    };
    if codex {
        let session = crate::session::read_meta(seat.dir).ok()?;
        if session.roster().iter().any(taken) {
            return None;
        }
        crate::deliver::direct::drain_queue(seat.dir, seat.slot, Some(seat));
    }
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
    let meta = crate::meta::Meta::parse(&text);
    if now != seat.conversation.as_bytes() || (codex && meta.roster().iter().any(taken)) {
        return None;
    }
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
    (strict_record(seat.dir, seat.slot).ok()? == next).then_some(())
}

/// The strict record with a line of `id`. A full one gives up only lines of
/// this very launch for conversations its meta no longer names.
fn guarded(seat: &Seat<'_>, id: &str) -> Option<Vec<u8>> {
    let cap = usize::try_from(crate::run::MUST_RESUME_CAP).ok()?;
    let mine = format!(" {}", seat.launch);
    let before = strict_record(seat.dir, seat.slot).ok()?;
    let (old, new) = (
        format!("{}{mine}", seat.conversation),
        format!("{id}{mine}"),
    );
    let mut next = with_line(&before, &new);
    if next.len() > cap {
        let others = before
            .split_inclusive(|byte| *byte == b'\n')
            .filter(|row| !row.trim_ascii_end().ends_with(mine.as_bytes()));
        let mut kept: Vec<u8> = others.flatten().copied().collect();
        if with_line(&before, &old) == before {
            kept = with_line(&kept, &old);
        }
        next = with_line(&kept, &new);
    }
    (next.len() <= cap).then_some(next)
}

/// Journal a replaced id, best effort: the row explains and gates nothing.
pub(crate) fn note(dir: &Path, (slot, agent): (&str, &str), summary: &str) {
    let _ = crate::store::open(dir).append_event(&crate::tracked::event_line(
        &crate::tracked::EventFields {
            ts: Timestamp::now(),
            actor: "ae",
            action: REPLACED,
            target: agent,
            reference: "",
            actor_slot: "",
            actor_session: "",
            target_slot: slot,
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
            summary,
            body_file: "",
        },
    ));
}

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

/// [`Process::born`] of `pid`.
fn birth(pid: u32) -> Option<i64> {
    if cfg!(target_os = "linux") {
        let path = PathBuf::from(format!("/proc/{pid}/stat"));
        let Ok(SourceRead::Ready(line)) = crate::store::read_nofollow_capped(&path, 4096) else {
            return None;
        };
        return stat_birth(&String::from_utf8_lossy(&line));
    }
    epoch(pid)
}

pub(crate) fn epoch(pid: u32) -> Option<i64> {
    let (true, printed) = crate::transport::run_ps_utc(&crate::procs::PsArgv::lstart_of(pid))?
    else {
        return None;
    };
    crate::procs::utc_birth(&printed)
}

fn pid_namespace(pid: u32) -> Option<String> {
    let link = std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok()?;
    link.into_os_string().into_string().ok()
}

fn process_record(store: &Path, pid: u32) -> Option<Vec<u8>> {
    let path = store.join("sessions").join(format!("{pid}.json"));
    match crate::store::read_nofollow_capped(&path, RECORD_CAP) {
        Ok(SourceRead::Ready(bytes)) => Some(bytes),
        _ => None,
    }
}

pub(crate) fn at_start(store: &Path, pid: u32, dir: &Path) -> Option<String> {
    let process = Process {
        pid,
        born: birth(pid)?,
    };
    named(
        &process_record(store, pid)?,
        process,
        &crate::doors::canonical_strict_dir(dir).ok()?,
    )
}

pub(crate) fn still_in(store: &Path, pid: u32, id: &str) -> Option<()> {
    let row = parsed(&process_record(store, pid)?)?;
    (only_str(&row, "sessionId")? == id).then_some(())
}

struct Pane<'a> {
    server: &'a ServerId,
    at: &'a str,
    /// The session and the agent the pane must still say it belongs to.
    owner: (&'a str, &'a str),
    binary: &'a str,
    store: PathBuf,
    work_dir: PathBuf,
}

impl World for Pane<'_> {
    fn process(&self) -> Option<Process> {
        let owner = crate::transport::observe_pane_owner(self.server, self.at)?;
        if (owner.session.as_str(), owner.agent.as_str()) != self.owner {
            return None;
        }
        let root = crate::transport::observe_pane_probe(self.server, self.at)?.pid?;
        let pid = crate::procs::outer_tool(&crate::procs::snapshot()?, root, self.binary).ok()?;
        let born = birth(pid)?;
        Some(Process { pid, born })
    }

    fn user_chat(&self, old: &str) -> Option<String> {
        use crate::deliver::direct;
        let title = crate::transport::observe_pane_title(self.server, self.at)
            .filter(|title| direct::elsewhere(title, old))?;
        let row = direct::titled(&self.store, &title)?;
        let id = only_str(&row, "id")?;
        (only_str(&row, "thread_source")? == "user"
            && Path::new(only_str(&row, "cwd")?) == self.work_dir)
            .then(|| id.to_owned())
    }

    fn record(&self, pid: u32) -> Option<Vec<u8>> {
        let bytes = process_record(&self.store, pid)?;
        // On Linux two namespaces can hold one pid with one start.
        let here = !cfg!(target_os = "linux")
            || pid_namespace(pid).is_some_and(|space| {
                let row = parsed(&bytes);
                let domain = row.as_ref().and_then(|row| only_str(row, "pidDomain"));
                domain.is_some_and(|domain| domain.ends_with(&format!(":{space}")))
            });
        here.then_some(bytes)
    }

    fn head(&self, id: &str) -> Option<Vec<u8>> {
        let tool = ToolKind::from_binary_name(self.binary);
        let path = crate::run::conversation_file(tool, id, &self.store, &self.work_dir).ok()?;
        head(&path)
    }
}

/// The first bytes of the conversation file at `path`.
pub(crate) fn head(path: &Path) -> Option<Vec<u8>> {
    let file = crate::store::open_regular(path).ok()?;
    let len = file.metadata().ok()?.len().min(HEAD);
    let mut bytes = vec![0; usize::try_from(len).ok()?];
    file.read_exact_at(&mut bytes, 0).ok()?;
    Some(bytes)
}

/// [`settled`] for the seat in `slot`; an unrecorded conversation is named.
pub(crate) fn settle_pane(dir: &Path, server: &ServerId, pane: &str, slot: &str) -> Verdict {
    let seen = in_pane(
        dir,
        server,
        (pane, slot),
        true,
        |seat, world| match settled(seat, world)? {
            (Verdict::Unknown, id) if id != seat.conversation => Some(Verdict::Unsettled(id)),
            (verdict, _) => Some(verdict),
        },
    );
    seen.unwrap_or(Verdict::Unknown)
}

/// What may be said of a ready tool that was started to resume `expected`.
pub(crate) fn opened_in(dir: &Path, server: &ServerId, at: (&str, &str), expected: &str) -> Opened {
    in_pane(dir, server, at, false, |seat, world| {
        observed(seat, world, expected)
    })
    .unwrap_or(Opened::Unchecked)
}

/// ONE look, so the id it reports is the id it recorded. That id counts by its
/// own line back to `expected`, also when another reader recorded it first.
fn observed(seat: &Seat<'_>, world: &impl World, expected: &str) -> Option<Opened> {
    let (mut verdict, id) = settled(seat, world)?;
    if matches!(verdict, Verdict::Same | Verdict::Moved(_)) {
        verdict = judge(expected, &id, |id| origin(world, id));
    }
    Some(match opened(true, &verdict) {
        Opened::Unchecked if id != expected => Opened::Elsewhere(id),
        said => said,
    })
}

/// Whether the live tool proves that it works in the recorded `id`, and a copy
/// of it could be recorded: what every key of ae's own answer needs.
pub(crate) fn may_copy(dir: &Path, server: &ServerId, at: (&str, &str), id: &str) -> bool {
    in_pane(dir, server, at, false, |seat, world| {
        guarded(seat, &"0".repeat(id.len()))?;
        (seat.conversation == id && seen(seat, world)?.1 == id).then_some(())
    })
    .is_some()
}

/// Ask `look` of the live seat in `slot`, as the session's meta describes it.
fn in_pane<T>(
    dir: &Path,
    server: &ServerId,
    (pane, slot): (&str, &str),
    follow: bool,
    look: impl FnOnce(&Seat<'_>, &Pane<'_>) -> Option<T>,
) -> Option<T> {
    let meta = crate::meta::read_bytes(dir).ok()?;
    let row = |key: &str| {
        let value = crate::meta::sole_value(&meta, &format!("{key}.{slot}"))?;
        std::str::from_utf8(value).ok()
    };
    let binary = row("agent_bin")?;
    let tool = ToolKind::from_binary_name(binary);
    let pinned = follow
        && tool == ToolKind::queued()
        && (crate::deliver::direct::pins(dir) || crate::run::steer::admitted(&meta, slot).is_ok());
    if !tool.names_its_conversation() && !pinned {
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
        at: pane,
        owner: (session, seat.agent),
        binary,
        store: PathBuf::from(store.strip_prefix("implicit:").unwrap_or(store)),
        work_dir: crate::doors::canonical_strict_dir(&work_dir).ok()?,
    };
    look(&seat, &world)
}

/// Whether the recorded id of `slot` is a copy found under the present launch:
/// that leaves a strict line of both, a resume that fell back leaves none.
pub(crate) fn copy_recorded(dir: &Path, slot: &str) -> bool {
    let meta = crate::meta::read_bytes(dir).unwrap_or_default();
    let row = |key: &str| crate::meta::sole_value(&meta, &format!("{key}.{slot}"));
    let line = row("harness_session").zip(row("launch_id"));
    let held = crate::refresh_facts::strict_record(dir, slot).unwrap_or_default();
    line.is_some_and(|(id, launch)| {
        let line = [id, launch].join(&b' ');
        held.split(|byte| *byte == b'\n').any(|row| row == line)
    })
}

/// The other conversation the process `pid` seems to work in: one cheap read
/// that decides whether a cycle asks [`settle_pane`]. It proves nothing.
pub(crate) fn differs(store: &Path, pid: u32, recorded: &str) -> Option<String> {
    let row = parsed(&process_record(store, pid)?)?;
    let id = only_str(&row, "sessionId").filter(|id| *id != recorded)?;
    Some(id.to_owned())
}

/// What a command may say of the conversation its start opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Opened {
    Expected,
    Copied(String),
    Elsewhere(String),
    Unchecked,
}

/// The report on a start whose tool was `seen` there. One that is not `ready`
/// proves nothing: under its open question it still names the recorded id.
pub(crate) fn opened(ready: bool, seen: &Verdict) -> Opened {
    match seen {
        Verdict::Same if ready => Opened::Expected,
        Verdict::Moved(id) if ready => Opened::Copied(id.clone()),
        _ => Opened::Unchecked,
    }
}

#[cfg(test)]
fn settle(seat: &Seat<'_>, world: &impl World) -> Verdict {
    settled(seat, world).map_or(Verdict::Unknown, |(verdict, _)| verdict)
}
#[cfg(test)]
pub(crate) mod pane_spec;
#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    clippy::similar_names,
    reason = "the frozen fixture writes and reads its own scratch files"
)]
mod tests;
