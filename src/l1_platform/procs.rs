//! The process-table snapshot and its descendant tree — the one non-tmux read
//! the watchdog's dead-check needs, kept PURE here and spawned through the
//! single sealed `ps` door in [`crate::transport`].

use std::collections::{HashMap, HashSet};

use crate::tool::ToolKind;

/// The fixed argv for the process-table snapshot, sealed the way
/// [`crate::git::GitArgv`] is: the inner vector is private, so no other module
/// can fabricate a `ps` command line and hand it to
/// [`crate::transport::run_ps`].
pub struct PsArgv(Vec<String>);

impl PsArgv {
    /// The snapshot argv.
    #[must_use]
    pub fn snapshot() -> Self {
        Self(vec![
            "-A".to_owned(),
            "-o".to_owned(),
            "pid=,ppid=,comm=".to_owned(),
        ])
    }

    /// The snapshot argv with each process's state flags ([`background_task`]).
    #[must_use]
    pub fn with_stat() -> Self {
        Self(vec![
            "-A".to_owned(),
            "-o".to_owned(),
            "pid=,ppid=,stat=,comm=".to_owned(),
        ])
    }

    /// The argv reading ONE process's controlling tty — frozen's `ps -o tty= -p
    /// $$`, which `ae next --attach` uses to tell a real pane from an inherited
    /// `$TMUX`.
    #[must_use]
    pub fn tty_of(pid: u32) -> Self {
        Self(vec![
            "-o".to_owned(),
            "tty=".to_owned(),
            "-p".to_owned(),
            pid.to_string(),
        ])
    }

    /// The argv reading ONE process's group, its terminal's foreground group
    /// and that terminal: `ps -o pgid=,tpgid=,tty= -p <pid>`, read by
    /// [`foreground_tty`].
    #[must_use]
    pub fn foreground_of(pid: u32) -> Self {
        Self(vec![
            "-o".to_owned(),
            "pgid=,tpgid=,tty=".to_owned(),
            "-p".to_owned(),
            pid.to_string(),
        ])
    }

    /// The argv reading ONE process's start: `ps -o lstart= -p <pid>`, which
    /// the app record and the lane lock both keep as a start identity.
    #[must_use]
    pub fn lstart_of(pid: u32) -> Self {
        Self(vec![
            "-o".to_owned(),
            "lstart=".to_owned(),
            "-p".to_owned(),
            pid.to_string(),
        ])
    }

    /// The argv reading the parent and the start of every process:
    /// `ps -axo pid=,ppid=,lstart=` ([`starts`]).
    #[must_use]
    pub fn all_starts() -> Self {
        Self(vec!["-axo".to_owned(), "pid=,ppid=,lstart=".to_owned()])
    }

    /// The argv reading the argv of the listed processes, at unlimited width:
    /// `ps -ww -o pid=,ppid=,stat=,args= -p <pid,…>` ([`set_watchers_aside`]).
    #[must_use]
    pub fn args_of(pids: &[u32]) -> Self {
        let pids: Vec<String> = pids.iter().map(u32::to_string).collect();
        Self(vec![
            "-ww".to_owned(),
            "-o".to_owned(),
            "pid=,ppid=,stat=,args=".to_owned(),
            "-p".to_owned(),
            pids.join(","),
        ])
    }

    /// The argv for the transport door to spawn.
    #[must_use]
    pub fn as_args(&self) -> &[String] {
        &self.0
    }
}

/// The most bytes a start identity keeps; a longer reading is no identity.
pub const START_IDENTITY_MAX: usize = 64;

/// The start identity [`PsArgv::lstart_of`] printed, as the version proof
/// records and compares it: its ASCII letters and digits, one to
/// [`START_IDENTITY_MAX`] of them, or `None` for a reading that keeps none or
/// too many. `ps` runs under `LC_ALL=C`, so the words do not move with the
/// locale; they are local time, so a reader under another `TZ` reads another
/// identity and proves nothing (fail closed).
#[must_use]
pub fn start_identity(printed: &str) -> Option<String> {
    let identity: String = printed
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    (1..=START_IDENTITY_MAX)
        .contains(&identity.len())
        .then_some(identity)
}

/// The instant a UTC start names in the C form `Thu Dec 24 14:26:48 2026`, in
/// unix seconds.
#[must_use]
pub(crate) fn utc_birth(printed: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut words = printed.split_ascii_whitespace();
    let (month, day) = (words.nth(1)?, words.next()?);
    let (clock, year) = (words.next()?, words.next()?);
    let month = MONTHS.iter().position(|name| *name == month)? + 1;
    let born =
        crate::time::Timestamp::parse(&format!("{year}-{month:02}-{day:0>2}T{clock}Z"))?.epoch();
    words.next().is_none().then_some(born)
}

/// Every running process with its parent and its start identity, from ONE `ps`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Starts {
    /// The parents, for [`lineage`]; the command names are not read.
    procs: Vec<Proc>,
    identities: HashMap<u32, String>,
}

/// What [`Starts`] shows of one process and a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place<'a> {
    /// It runs as the pane's root process or below it, with this start identity.
    Inside(&'a str),
    /// It does not run, or its whole ancestry misses the pane.
    Gone,
    /// It runs, but the pane is not known or the ancestry has a gap.
    Unknown,
}

impl Starts {
    /// Where `pid` is, for a seat whose pane has the root process `pane`.
    pub(crate) fn of(&self, pane: Option<u32>, pid: u32) -> Place<'_> {
        let Some(identity) = self.identities.get(&pid) else {
            return Place::Gone;
        };
        let Some(root) = pane else {
            return Place::Unknown;
        };
        if root == pid {
            return Place::Inside(identity);
        }
        match lineage(&self.procs, root, pid) {
            Lineage::Under => Place::Inside(identity),
            Lineage::Clear => Place::Gone,
            Lineage::Broken(_) => Place::Unknown,
        }
    }

    /// `None` for any row that names no process, parent and start, because a
    /// dropped row would read as a process that is gone.
    pub(crate) fn parse(printed: &str) -> Option<Self> {
        let mut read = Self::default();
        for line in printed.lines().filter(|line| !line.trim().is_empty()) {
            let (pid, rest) = split_first_token(line)?;
            let (parent, start) = split_first_token(rest)?;
            let pid = pid.parse().ok()?;
            read.procs.push(Proc {
                pid,
                ppid: parent.parse().ok()?,
                comm: String::new(),
            });
            read.identities.insert(pid, start_identity(start)?);
        }
        Some(read)
    }
}

/// Every running process, or `None` when the reading proves nothing: `ps` did
/// not run, a row is damaged, or this very process is missing.
#[must_use]
pub(crate) fn starts() -> Option<Starts> {
    let (_, printed) = crate::transport::run_ps_observed(&PsArgv::all_starts())?;
    Starts::parse(&printed).filter(|read| read.identities.contains_key(&std::process::id()))
}

/// One row of the process table: a pid, its parent, and its command name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub comm: String,
}

/// Whether the agent named by the slot's binary runs beneath a pane — the third
/// state, `Unknown`, is the snapshot that could not be taken or parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Descendancy {
    /// A descendant process is named the agent binary — the agent is alive.
    Present,
    /// The snapshot is good and no descendant matches — the agent is gone.
    Absent,
    /// The snapshot is good and no descendant matches, but the kernel hides
    /// processes from this reader and the pane's terminal is held by a
    /// process group the table does not list ([`observed_descendancy`]).
    /// Something runs there that ae cannot see: neither alive nor dead.
    Obscured,
    /// No usable snapshot; the dead-check must NOT fire on this.
    Unknown,
}

/// The shells the dead-check treats as "no agent in the foreground".
#[must_use]
pub fn command_is_shell(cmd: &str) -> bool {
    matches!(cmd, "bash" | "zsh" | "fish" | "sh" | "dash" | "")
}

/// Parse `ps -A -o pid=,ppid=,comm=` output into rows, or `None` if ANY
/// non-blank line is not `<pid> <ppid> <comm>` with numeric pids and a
/// non-empty command.
#[allow(
    clippy::similar_names,
    reason = "pid and ppid are the canonical process-table field names; renaming them to satisfy the lint would obscure the domain, not clarify it"
)]
#[must_use]
pub fn parse_table(raw: &str) -> Option<Vec<Proc>> {
    let mut out = Vec::new();
    for line in raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (pid_str, rest) = split_first_token(line)?;
        let (ppid_str, comm) = split_first_token(rest)?;
        let comm = comm.trim();
        if comm.is_empty() {
            return None;
        }
        let pid = pid_str.parse::<u32>().ok()?;
        let ppid = ppid_str.parse::<u32>().ok()?;
        out.push(Proc {
            pid,
            ppid,
            comm: comm.to_owned(),
        });
    }
    Some(out)
}

/// The first whitespace-delimited token of `s`, and the remainder after the
/// whitespace run.
fn split_first_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(i) => Some((&s[..i], &s[i..])),
        None => Some((s, "")),
    }
}

/// Whether a process named `agent_bin` is a descendant of `pane_pid` in the
/// snapshot — one ancestor walk for the whole table rather than one per
/// candidate.
#[must_use]
pub fn has_descendant_named(procs: &[Proc], pane_pid: u32, agent_bin: &str) -> bool {
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    for (idx, p) in procs.iter().enumerate() {
        children.entry(p.ppid).or_default().push(idx);
    }
    let mut visited: HashSet<u32> = HashSet::new();
    let mut stack: Vec<u32> = vec![pane_pid];
    while let Some(pid) = stack.pop() {
        if !visited.insert(pid) {
            continue;
        }
        let Some(kids) = children.get(&pid) else {
            continue;
        };
        for &idx in kids {
            let child = &procs[idx];
            if name_matches(&child.comm, agent_bin) {
                return true;
            }
            stack.push(child.pid);
        }
    }
    false
}

/// Where `pid` stands relative to `ancestor` — the walk [`has_descendant_named`]
/// makes downwards, made UPWARDS from one known pid.
///
/// A seat cannot reseat itself, and the pane id is only half of that rule: a
/// caller the target's own tool started may carry no `$TMUX_PANE` to compare,
/// and the process tree is the other half. Walks up with a visited set,
/// because a damaged table can name a cycle and this may not hang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lineage {
    /// `ancestor` is on its way up.
    Under,
    /// The walk reached pid 1 or 0 without meeting `ancestor`.
    Clear,
    /// The walk stopped here: the table has no row for this pid, or a cycle.
    Broken(u32),
}

/// THE upward walk. A gap is [`Lineage::Broken`], never clear: ae cannot place
/// a process whose parent it never saw.
#[must_use]
pub(crate) fn lineage(procs: &[Proc], ancestor: u32, pid: u32) -> Lineage {
    let parents: HashMap<u32, u32> = procs.iter().map(|proc| (proc.pid, proc.ppid)).collect();
    let mut visited: HashSet<u32> = HashSet::new();
    let mut current = pid;
    while visited.insert(current) {
        let Some(&parent) = parents.get(&current) else {
            return Lineage::Broken(current);
        };
        if parent == ancestor {
            return Lineage::Under;
        }
        if parent <= 1 {
            return Lineage::Clear;
        }
        current = parent;
    }
    Lineage::Broken(current)
}

/// Whether ANY process at all runs beneath `pane_pid` — the question "is this
/// pane's shell busy", which [`has_descendant_named`] cannot answer because it
/// asks about ONE name.
///
/// A descendant at any depth implies a direct CHILD, so this is one pass over
/// the table rather than a second tree walk.
///
/// `None` for the pid is FALSE, never "busy": a pane whose pid could not be
/// read is a gap in the liveness proof, and the liveness owner refuses it as
/// unproven. Answering "busy" here would spend that gap on the wrong refusal.
#[must_use]
pub(crate) fn has_any_descendant(procs: &[Proc], pane_pid: Option<u32>) -> bool {
    let Some(pane_pid) = pane_pid else {
        return false;
    };
    procs.iter().any(|proc| proc.ppid == pane_pid)
}

/// Compose a snapshot into a [`Descendancy`]: `None` (no usable snapshot) is
/// `Unknown`; a good snapshot is `Present`/`Absent` by the descendant walk.
#[must_use]
pub fn descendancy(table: Option<&[Proc]>, pane_pid: u32, agent_bin: &str) -> Descendancy {
    match table {
        None => Descendancy::Unknown,
        Some(procs) => {
            if has_descendant_named(procs, pane_pid, agent_bin) {
                Descendancy::Present
            } else {
                Descendancy::Absent
            }
        }
    }
}

/// Whether the kernel hides processes from this reader: a full table lists
/// pid 1, and `hidepid=invisible` or `ProtectProc=invisible` hide it, with
/// every other process this reader may not inspect.
#[must_use]
pub fn restricted(procs: &[Proc]) -> bool {
    !procs.iter().any(|proc| proc.pid == 1)
}

/// The foreground group of a terminal another group holds, from what
/// [`PsArgv::foreground_of`] printed for the group's would-be leader: the one
/// row's terminal foreground group when it is positive and not the row's own
/// group, on a real terminal. `None` for anything else, a `-1` foreground
/// (no terminal) and an unparsable row included.
#[must_use]
pub fn foreign_foreground(printed: &str) -> Option<u32> {
    let mut words = printed.split_whitespace();
    let (Some(group), Some(front), Some(tty), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return None;
    };
    let group: u32 = group.parse().ok()?;
    let front = u32::try_from(front.parse::<i64>().ok()?).ok()?;
    let foreign = group > 0 && front > 0 && front != group;
    (foreign && !matches!(tty, "?" | "??" | "-")).then_some(front)
}

/// [`descendancy`] for a pane whose foreground tmux names `current_command`,
/// with the one case the walk alone gets wrong: on Linux, where tmux names
/// the pane's shell when it may not read the foreground process, an `Absent`
/// walk under a shell or empty command, over a [`restricted`] table that
/// lists the pane root, reads the root's terminal once through `read_front`.
/// A [`foreign_foreground`] group the table does not list makes it
/// [`Descendancy::Obscured`]. Every other reading, a failed read included,
/// keeps the walk's answer, so a bare shell that holds its own terminal is
/// `Absent` on every host.
#[must_use]
pub fn observed_descendancy_with(
    linux: bool,
    table: Option<&[Proc]>,
    (pane_pid, agent_bin): (u32, &str),
    current_command: &str,
    read_front: impl FnOnce(u32) -> Option<String>,
) -> Descendancy {
    let walk = descendancy(table, pane_pid, agent_bin);
    let Some(procs) = table else {
        return walk;
    };
    let listed = |pid: u32| procs.iter().any(|proc| proc.pid == pid);
    if walk != Descendancy::Absent
        || !linux
        || !command_is_shell(current_command)
        || !restricted(procs)
        || !listed(pane_pid)
    {
        return walk;
    }
    let front = read_front(pane_pid).as_deref().and_then(foreign_foreground);
    if front.is_some_and(|front| !listed(front)) {
        Descendancy::Obscured
    } else {
        walk
    }
}

/// [`observed_descendancy_with`] on this host, reading the pane root's
/// terminal through the `ps` door.
#[must_use]
pub fn observed_descendancy(
    table: Option<&[Proc]>,
    pane: (u32, &str),
    current_command: &str,
) -> Descendancy {
    observed_descendancy_with(
        cfg!(target_os = "linux"),
        table,
        pane,
        current_command,
        |pid| {
            let (succeeded, printed) = crate::transport::run_ps(&PsArgv::foreground_of(pid));
            succeeded.then_some(printed)
        },
    )
}

/// Which harness a pane is OBSERVED to run — for DIAGNOSIS only.
///
/// A seat's identity is its records, and nothing here may rewrite them or
/// authorise a stop. What this answers is the question a refusal and `ae
/// doctor` owe a human when the records and the pane disagree: WHAT runs
/// there instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    /// A shell holds the foreground and the tree shows no known harness.
    Shell,
    /// Every known harness the foreground word or the pane's process tree
    /// names, deduplicated and sorted by name.
    Harness(Vec<ToolKind>),
    /// A foreground that is no shell and names no harness, over a tree that
    /// shows none — a human's editor, or a tool ae does not know.
    Unrecognised(String),
    /// The pid or the process table is missing, so the tree was never read.
    Unknown,
}

/// THE ONE foreground-to-tool mapping, from the readings a caller already took.
///
/// Measured 2026-09-23 on macOS, Claude Code's native install: `claude` is a
/// symlink to `versions/<version>`, so tmux's `pane_current_command` reads the
/// VERSION (`2.1.280`) while `ps -o comm=` reads the invoked path
/// (`…/bin/claude`). The tree carries the real name, so no version grammar is
/// guessed at: a bare `2.1.274` with no table to corroborate it is
/// [`Observed::Unrecognised`].
#[must_use]
pub(crate) fn observed_harness(
    foreground: &str,
    pane_pid: Option<u32>,
    table: Option<&[Proc]>,
) -> Observed {
    let mut tools: Vec<ToolKind> = harness_of(foreground).into_iter().collect();
    if let (Some(pid), Some(rows)) = (pane_pid, table) {
        let rows = harness_rows(rows, pid);
        tools.extend(
            rows.iter()
                .filter(|row| row.2 == Lineage::Under)
                .map(|row| row.0),
        );
    }
    tools.sort_by_key(|tool| tool.as_str());
    tools.dedup();
    if !tools.is_empty() {
        return Observed::Harness(tools);
    }
    if pane_pid.is_none() || table.is_none() {
        return Observed::Unknown;
    }
    if command_is_shell(foreground) {
        Observed::Shell
    } else {
        Observed::Unrecognised(foreground.to_owned())
    }
}

/// What a pane may be CALLED to run: [`observed_harness`] over a COVERED tree
/// only — the pane's root is in the table and no harness is left that ae cannot
/// place — else [`Observed::Unknown`]. The same readings a reseat's stop
/// refuses on, asked by `ae doctor` and `ae list` alike, so neither can claim a
/// mismatch the other would call unknown.
#[must_use]
pub(crate) fn covered_reading(
    foreground: &str,
    pane_pid: Option<u32>,
    table: Option<&[Proc]>,
) -> Observed {
    match (pane_pid, table) {
        (Some(pid), Some(rows))
            if rows.iter().any(|row| row.pid == pid)
                && harness_rows(rows, pid)
                    .iter()
                    .all(|row| row.2 == Lineage::Under) =>
        {
            observed_harness(foreground, Some(pid), Some(rows))
        }
        _ => Observed::Unknown,
    }
}

/// Whether the harnesses a pane runs disagree with the one tool its seat
/// records: anything but exactly that tool — the recorded one beside another is
/// never clean. The ONE predicate behind `ae doctor`'s `seat-identity` and
/// `ae list`'s `harness:` cell.
#[must_use]
pub(crate) fn harness_disagrees(tools: &[ToolKind], recorded: &str) -> bool {
    !matches!(tools, [only] if name_matches(recorded, only.as_str()))
}

/// The known harness one process name belongs to — basename, `.exe` tolerant.
fn harness_of(comm: &str) -> Option<ToolKind> {
    let base = comm.rsplit('/').next().unwrap_or(comm);
    ToolKind::from_known_binary_name(strip_exe(base))
}

/// Every row naming a known harness that is the pane's root, runs beneath it
/// ([`Lineage::Under`]), or cannot be placed at all ([`Lineage::Broken`]) — in
/// table order. A harness that provably runs elsewhere is left out.
pub(crate) fn harness_rows(procs: &[Proc], pane_pid: u32) -> Vec<(ToolKind, &Proc, Lineage)> {
    procs
        .iter()
        .filter_map(|proc| {
            let tool = harness_of(&proc.comm)?;
            let place = if proc.pid == pane_pid {
                Lineage::Under
            } else {
                lineage(procs, pane_pid, proc.pid)
            };
            (place != Lineage::Clear).then_some((tool, proc, place))
        })
        .collect()
}

/// The pane's one recorded tool; unreadable rows that might hide another hold.
pub(crate) fn tool_in(table: &[(Proc, String)], pane_pid: u32, bin: &str) -> Option<u32> {
    let procs: Vec<Proc> = table.iter().map(|(proc, _)| proc.clone()).collect();
    if table.iter().any(|(proc, stat)| {
        !readable_stat(proc, stat)
            && (proc.pid == pane_pid || lineage(&procs, pane_pid, proc.pid) != Lineage::Clear)
    }) {
        return None;
    }
    let mut found = harness_rows(&procs, pane_pid)
        .into_iter()
        .filter(|(_, proc, place)| *place == Lineage::Under && name_matches(&proc.comm, bin))
        .map(|(_, proc, _)| proc.pid);
    let pid = found.next()?;
    found.next().is_none().then_some(pid)
}

/// The ONE live `tool` process under the pane: its outermost row there. None,
/// two, or one ae cannot place names no start.
pub(crate) fn outer_tool(procs: &[Proc], pane_pid: u32, tool: &str) -> Result<u32, String> {
    let kind = ToolKind::from_known_binary_name(tool).ok_or("unknown tool")?;
    let rows: Vec<(&Proc, Lineage)> = harness_rows(procs, pane_pid)
        .into_iter()
        .filter(|(found, _, _)| *found == kind)
        .map(|(_, proc, place)| (proc, place))
        .collect();
    if rows.iter().any(|(_, place)| *place != Lineage::Under) {
        return Err(format!("a {tool} process ae cannot place"));
    }
    let outer: Vec<u32> = rows
        .iter()
        .filter(|(proc, _)| !rows.iter().any(|(parent, _)| parent.pid == proc.ppid))
        .map(|(proc, _)| proc.pid)
        .collect();
    match outer.as_slice() {
        [pid] => Ok(*pid),
        [] => Err(format!("no live {tool} under the pane")),
        _ => Err(format!("more than one {tool} under the pane")),
    }
}

/// Basename compare tolerant of a trailing `.exe` on either operand — the ONE
/// name equality, shared by the descendant walk and by every caller that
/// compares a foreground command with a recorded binary or its live family.
#[must_use]
pub(crate) fn name_matches(comm: &str, agent_bin: &str) -> bool {
    let base = comm.rsplit('/').next().unwrap_or(comm);
    let (live, recorded) = (strip_exe(base), strip_exe(agent_bin));
    live == recorded
        || ToolKind::from_known_binary_name(recorded)
            .is_some_and(|kind| kind.adapter().process_name_matches(live))
}

fn strip_exe(s: &str) -> &str {
    s.strip_suffix(".exe").unwrap_or(s)
}

/// The live process table, parsed — `None` when `ps` could not be run or its
/// output did not parse (both are [`Descendancy::Unknown`] upstream, never a
/// dead agent).
#[must_use]
pub fn snapshot() -> Option<Vec<Proc>> {
    let (succeeded, stdout) = crate::transport::run_ps(&PsArgv::snapshot());
    if succeeded {
        parse_table(&stdout)
    } else {
        None
    }
}

/// `ps -A -o pid=,ppid=,stat=,comm=` rows, retaining unreadable names and states
/// for the caller's lineage proof. Missing pid/ppid/stat or invalid pids reject
/// the whole table: those rows cannot be placed safely.
#[must_use]
pub(crate) fn parse_stat_table(raw: &str) -> Option<Vec<(Proc, String)>> {
    let mut out = Vec::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let (own, rest) = split_first_token(line)?;
        let (parent, rest) = split_first_token(rest)?;
        let (stat, comm) = split_first_token(rest)?;
        let comm = comm.trim();
        let row = Proc {
            pid: own.parse().ok()?,
            ppid: parent.parse().ok()?,
            comm: comm.to_owned(),
        };
        out.push((row, stat.to_owned()));
    }
    Some(out)
}

/// One state letter then BSD/procps flags.
fn readable_state(stat: &str) -> bool {
    let mut flags = stat.chars();
    flags
        .next()
        .is_some_and(|state| "DIPRSTUWXZt".contains(state))
        && flags.all(|flag| "+<>AEHLNSVWXls".contains(flag))
}

/// A [`readable_state`] with a known command name.
fn readable_stat(proc: &Proc, stat: &str) -> bool {
    !proc.comm.is_empty() && readable_state(stat)
}

/// Whether the tool process `tool` runs a BACKGROUND task: a shell beneath it
/// leading its own session (`s`), as a command claude and codex run does and
/// an idle tool's MCP wrapper shell does not (measured). `None` is unknown.
/// [`stat_snapshot`] takes the session flag from the tool's own file watcher.
#[must_use]
pub(crate) fn background_task(table: Option<&[(Proc, String)]>, tool: u32) -> Option<bool> {
    let table = table?;
    let procs: Vec<Proc> = table.iter().map(|(proc, _)| proc.clone()).collect();
    procs.iter().find(|proc| proc.pid == tool)?;
    if table.iter().any(|(proc, stat)| {
        !readable_stat(proc, stat)
            && (proc.pid == tool || lineage(&procs, tool, proc.pid) != Lineage::Clear)
    }) {
        return None;
    }
    Some(table.iter().any(|(proc, stat)| {
        runs_a_shell(proc)
            && stat.contains('s')
            && proc.pid != tool
            && lineage(&procs, tool, proc.pid) != Lineage::Clear
    }))
}

/// The seat's tool under `pane_pid`: every row named `bin` there, which must
/// form ONE ancestor chain (a launcher and its inner process of the same
/// kind), outermost first. No row, a row ae cannot place, or two rows on
/// parallel branches is `None`: ae cannot say which process is the seat.
fn tool_chain(procs: &[Proc], pane_pid: u32, bin: &str) -> Option<Vec<u32>> {
    let mut chain: Vec<u32> = Vec::new();
    for proc in procs.iter().filter(|proc| name_matches(&proc.comm, bin)) {
        if proc.pid != pane_pid {
            match lineage(procs, pane_pid, proc.pid) {
                Lineage::Under => {}
                Lineage::Clear => continue,
                Lineage::Broken(_) => return None,
            }
        }
        chain.push(proc.pid);
    }
    let under = |a: u32, b: u32| lineage(procs, a, b) == Lineage::Under;
    // A total order by ancestry, or no single seat.
    for (index, a) in chain.iter().enumerate() {
        if chain[index + 1..]
            .iter()
            .any(|b| !under(*a, *b) && !under(*b, *a))
        {
            return None;
        }
    }
    let members = chain.clone();
    chain.sort_by_key(|pid| chain_depth(procs, &members, *pid));
    (!chain.is_empty()).then_some(chain)
}

/// How many other chain members sit above `pid`.
fn chain_depth(procs: &[Proc], chain: &[u32], pid: u32) -> usize {
    chain
        .iter()
        .filter(|ancestor| lineage(procs, **ancestor, pid) == Lineage::Under)
        .count()
}

/// Whether the seat's tool runs a live TASK (#283): a session-leading (`s`),
/// live (not `Z`) DIRECT child of the tool chain that is either a non-shell
/// command — a shell that exec-ed into it (codex 0.167: `codex -> sleep Ss`)
/// — or a shell with a live non-shell descendant at any depth (claude
/// 2.1.x: `claude -> zsh Ss -> cargo`). An idle tool's MCP children are not
/// session leaders, and its session-leading MCP processes are grandchildren
/// (measured, `.local/chal225/ptree-*.txt` of the slice), so neither counts.
/// Claude Code's own file watcher is no task either: [`stat_snapshot`] takes its
/// session flag ([`set_watchers_aside`]).
/// `None` is unknown: no table, no single tool chain, a tool row ae cannot
/// read, or no task proven while a row at or beneath the tool cannot be read
/// (it may be the task or its witness).
///
/// A task is PROVEN by readable rows alone (#312): the task root and its
/// witness (the root itself when it is a non-shell command, else a live
/// non-shell descendant) must each read, and the pid/ppid walk between them
/// needs no state. A transient `?N (ae)` row — a process between fork/exec or
/// exit, present almost all the time under a running test suite on macOS —
/// can therefore neither void a proven task nor be told apart from a hidden
/// one when none is proven.
#[must_use]
pub fn task_running(table: Option<&[(Proc, String)]>, pane_pid: u32, bin: &str) -> Option<bool> {
    let table = table?;
    let procs: Vec<Proc> = table.iter().map(|(proc, _)| proc.clone()).collect();
    let chain = tool_chain(&procs, pane_pid, bin)?;
    let root = *chain.first()?;
    // The tool's own rows name the seat; one that cannot be read is unknown
    // whatever else the table shows.
    if table
        .iter()
        .any(|(proc, stat)| chain.contains(&proc.pid) && !readable_stat(proc, stat))
    {
        return None;
    }
    let live = |stat: &str| !stat.starts_with('Z');
    let proven = table.iter().any(|(task, stat)| {
        readable_stat(task, stat)
            && chain.contains(&task.ppid)
            && !chain.contains(&task.pid)
            && stat.contains('s')
            && live(stat)
            && (!runs_a_shell(task)
                || table.iter().any(|(below, below_stat)| {
                    readable_stat(below, below_stat)
                        && live(below_stat)
                        && !runs_a_shell(below)
                        && lineage(&procs, task.pid, below.pid) == Lineage::Under
                }))
    });
    if proven {
        return Some(true);
    }
    let hidden = table.iter().any(|(proc, stat)| {
        !readable_stat(proc, stat)
            && (proc.pid == root || lineage(&procs, root, proc.pid) != Lineage::Clear)
    });
    (!hidden).then_some(false)
}

/// The plain `pid ppid comm` table a stat reading stands in for, with
/// [`parse_table`]'s validity: a row with no command name makes it `None`
/// (unknown), so the liveness readers see exactly what the plain snapshot
/// would have given them. The stat flags are not part of that contract.
#[must_use]
pub fn plain_table(stat: Option<&[(Proc, String)]>) -> Option<Vec<Proc>> {
    let rows = stat?;
    if rows.iter().any(|(proc, _)| proc.comm.is_empty()) {
        return None;
    }
    Some(rows.iter().map(|(proc, _)| proc.clone()).collect())
}

/// The live state table; failed reads or structural damage yield `None`. The one
/// further `ps` read asks only for the argv of the watcher candidates.
#[must_use]
pub(crate) fn stat_snapshot() -> Option<Vec<(Proc, String)>> {
    let (succeeded, stdout) = crate::transport::run_ps(&PsArgv::with_stat());
    let mut table = succeeded.then(|| parse_stat_table(&stdout)).flatten()?;
    set_watchers_aside(&mut table, |pids| {
        let (succeeded, printed) = crate::transport::run_ps(&PsArgv::args_of(pids));
        succeeded.then_some(printed)
    });
    Some(table)
}

/// The shell script Claude Code runs its own file watcher under, byte for byte.
const WATCHER_SCRIPT: &str = r#"exec 3<&0; "$@" & watcher=$!; (read -r _ <&3; kill 0) & stopper=$!; wait $watcher; kill $stopper"#;

/// Drop the session flag of Claude Code's own file watcher from `table`, so no
/// reader takes it for a job: the tool keeps it for as long as it lives. `read`
/// is asked ONCE, for the candidates alone, for what [`PsArgv::args_of`] prints.
/// A candidate it does not confirm (same pid and parent, a readable and live
/// session leader, the exact argv under a shell) keeps its flag, so the old
/// reading stands. Every other row keeps every flag, and pids, parents and
/// states are as `ps` gave them.
pub(crate) fn set_watchers_aside(
    table: &mut [(Proc, String)],
    read: impl FnOnce(&[u32]) -> Option<String>,
) {
    let candidates = watcher_candidates(table);
    if candidates.is_empty() {
        return;
    }
    let Some(printed) = read(&candidates) else {
        return;
    };
    for (pid, ppid) in printed.lines().filter_map(file_watcher_row) {
        if let Some((_, stat)) = table.iter_mut().find(|(proc, _)| {
            proc.pid == pid && proc.ppid == ppid && candidates.contains(&proc.pid)
        }) {
            stat.retain(|flag| flag != 's');
        }
    }
}

/// The rows that could be that watcher: a readable, live, session-leading shell
/// directly under a claude, with a readable live `git` child.
fn watcher_candidates(table: &[(Proc, String)]) -> Vec<u32> {
    let live = |proc: &Proc, stat: &str| readable_stat(proc, stat) && !stat.starts_with('Z');
    table
        .iter()
        .filter(|(shell, stat)| {
            live(shell, stat)
                && stat.contains('s')
                && runs_a_shell(shell)
                && table.iter().any(|(parent, _)| {
                    parent.pid == shell.ppid && name_matches(&parent.comm, "claude")
                })
                && table.iter().any(|(child, child_stat)| {
                    child.ppid == shell.pid
                        && live(child, child_stat)
                        && name_matches(&child.comm, "git")
                })
        })
        .map(|(shell, _)| shell.pid)
        .collect()
}

/// The pid and parent of one [`PsArgv::args_of`] row that is the watcher, still
/// a readable and live session leader.
#[allow(
    clippy::similar_names,
    reason = "pid and ppid are the canonical process-table field names"
)]
fn file_watcher_row(line: &str) -> Option<(u32, u32)> {
    let (pid, rest) = split_first_token(line)?;
    let (ppid, rest) = split_first_token(rest)?;
    let (stat, argv) = split_first_token(rest)?;
    let leads = readable_state(stat) && !stat.starts_with('Z') && stat.contains('s');
    let watcher = leads && is_file_watcher(argv.trim());
    watcher.then_some(())?;
    Some((pid.parse().ok()?, ppid.parse().ok()?))
}

/// Whether `argv` is a shell running [`WATCHER_SCRIPT`] over
/// `git … fsmonitor--daemon run`.
fn is_file_watcher(argv: &str) -> bool {
    argv.split_once(" -c ")
        .filter(|(shell, _)| is_shell_name(shell))
        .and_then(|(_, rest)| rest.strip_prefix(WATCHER_SCRIPT))
        .and_then(|rest| rest.strip_prefix(" sh "))
        .is_some_and(|command| {
            let program = command.split(' ').next().unwrap_or_default();
            program.rsplit('/').next() == Some("git") && command.ends_with(" fsmonitor--daemon run")
        })
}

/// Whether the row's command name is one of the shells.
pub(crate) fn runs_a_shell(proc: &Proc) -> bool {
    is_shell_name(&proc.comm)
}

/// Whether a command path or login spelling names one of the shells.
fn is_shell_name(command: &str) -> bool {
    let base = command.rsplit('/').next().unwrap_or(command);
    command_is_shell(base.trim_start_matches('-'))
}

/// A process's controlling tty only when ps reports one unambiguous name.
pub(crate) fn pid_tty(pid: u32) -> Option<String> {
    let (ok, stdout) = crate::transport::run_ps(&PsArgv::tty_of(pid));
    let mut fields = stdout.split_whitespace();
    let tty = fields.next()?;
    (ok && fields.next().is_none() && !matches!(tty, "?" | "??" | "-")).then(|| tty.to_owned())
}

/// This process's controlling tty, or `None` when it has none.
#[must_use]
pub fn own_tty() -> Option<String> {
    let (succeeded, stdout) = crate::transport::run_ps(&PsArgv::tty_of(std::process::id()));
    if !succeeded {
        return None;
    }
    let tty: String = stdout.chars().filter(|ch| !ch.is_whitespace()).collect();
    match tty.as_str() {
        "" | "?" | "??" | "-" => None,
        _ => Some(tty),
    }
}

/// The terminal on which `pid` leads the foreground process group, from what
/// [`PsArgv::foreground_of`] printed: `None` unless the one row names `pid`
/// as the process group, as the terminal's foreground group, and a terminal.
#[must_use]
pub fn foreground_tty(printed: &str, pid: u32) -> Option<&str> {
    let mut words = printed.split_whitespace();
    let (Some(group), Some(front), Some(tty), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return None;
    };
    let leads = [group, front].iter().all(|word| word.parse() == Ok(pid));
    (leads && !matches!(tty, "?" | "??" | "-")).then_some(tty)
}

/// The directory Linux itself names for `pid`: `/proc/<pid>/cwd`, resolved
/// through the strict directory door. `None` when the kernel will not say, as
/// for a process this one may not inspect, or it names no directory.
///
/// On Linux tmux names the pane SESSION LEADER's directory as a pane's when it
/// cannot read the foreground leader's, so its answer alone is not the tool's;
/// macOS tmux has no such fallback. A product read by the lead ruling of
/// 2026-12-05 under the owner rule that `auto_trust` answers only for a
/// directory ae chose; its one product caller is `autotrust::stands_in`.
#[must_use]
pub fn proc_cwd(pid: u32) -> Option<std::path::PathBuf> {
    let link = format!("/proc/{pid}/cwd");
    crate::doors::canonical_strict_dir(std::path::Path::new(&link)).ok()
}

#[cfg(test)]
#[path = "../../tests/it/statrow_verdict_spec.rs"]
mod statrow_verdict_spec;

#[cfg(test)]
#[path = "../../tests/it/procs_task225_spec.rs"]
mod procs_task225_spec;
#[cfg(test)]
#[path = "../../tests/it/procs_transient312_spec.rs"]
mod procs_transient312_spec;
#[cfg(test)]
#[path = "../../tests/it/procs_watcher_spec.rs"]
mod procs_watcher_spec;
#[cfg(test)]
#[path = "../../tests/it/statrow_tool_spec.rs"]
mod statrow_tool_spec;

#[cfg(test)]
mod tests {
    use super::{
        Descendancy, Place, Proc, PsArgv, Starts, command_is_shell, descendancy,
        has_descendant_named, parse_table,
    };

    #[test]
    fn a_started_process_counts_only_in_its_own_pane() {
        let printed = "    1     0 Mon Dec 21 08:00:00 2026\n\
                       \x20  10     1 Tue Dec 22 09:00:00 2026\n\
                       \x20  11    10 Tue Dec 22 10:00:00 2026\n\
                       \x20  12    11 Tue Dec 22 10:00:01 2026\n\
                       \x20  30    29 Tue Dec 22 10:00:02 2026\n";
        let read = Starts::parse(printed).expect("whole rows");
        for pane in [12, 11, 10] {
            let inside = Place::Inside("TueDec221000012026");
            assert_eq!(read.of(Some(pane), 12), inside, "{pane}");
        }
        assert_eq!(read.of(Some(12), 11), Place::Gone, "above the pane");
        assert_eq!(read.of(Some(30), 12), Place::Gone, "another pane");
        assert_eq!(read.of(None, 13), Place::Gone, "no such process");
        assert_eq!(read.of(None, 12), Place::Unknown, "no pane is known");
        assert_eq!(read.of(Some(10), 30), Place::Unknown, "a gap above it");
        for damaged in ["x 1 Mon\n", "12 x Mon\n", "12 11\n", "12\n"] {
            assert!(
                Starts::parse(&format!("{printed}{damaged}")).is_none(),
                "{damaged}"
            );
        }
        let own = std::process::id();
        let live = super::starts().expect("this host's processes");
        assert!(matches!(live.of(Some(own), own), Place::Inside(_)));
    }

    /// The cwd proof of a wrapped trust folder rests on it: only a row naming
    /// the pid as both groups, on a terminal, is a foreground leader.
    #[test]
    fn only_a_pid_leading_its_terminals_foreground_group_names_that_terminal() {
        use super::foreground_tty;
        assert_eq!(
            PsArgv::foreground_of(41).as_args(),
            ["-o", "pgid=,tpgid=,tty=", "-p", "41"]
        );
        assert_eq!(
            foreground_tty("   41    41 ttys012  \n", 41),
            Some("ttys012")
        );
        assert_eq!(foreground_tty("41 41 pts/3\n", 41), Some("pts/3"));
        for (label, printed) in [
            ("in another group", "40 40 ttys012\n"),
            ("its group in the background", "41 40 ttys012\n"),
            ("another group's member in front", "40 41 ttys012\n"),
            ("no terminal", "41 0 ??\n"),
            ("a foreground group but no terminal", "41 41 ??\n"),
            ("linux without a terminal", "41 41 ?\n"),
            ("a dash terminal", "41 41 -\n"),
            ("no terminal column", "41 41\n"),
            ("two rows", "41 41 ttys012\n41 41 ttys012\n"),
            ("a negative group", "41 -1 ttys012\n"),
            ("words", "pid pid ttys012\n"),
            ("nothing", ""),
        ] {
            assert_eq!(foreground_tty(printed, 41), None, "{label}");
        }
    }

    #[test]
    fn the_shell_set_is_exactly_the_bash_command_is_shell_case() {
        for shell in ["bash", "zsh", "fish", "sh", "dash", ""] {
            assert!(command_is_shell(shell), "{shell:?} is a shell");
        }
        for other in [
            "claude",
            "codex",
            "opencode.exe",
            "python",
            "node",
            "bashx",
            "ssh",
        ] {
            assert!(!command_is_shell(other), "{other:?} is not a shell");
        }
    }

    /// Shapes measured in `.local/effort/idle-trees.md`: an idle claude keeps
    /// an MCP wrapper `/bin/sh` (`S+`) running docker; a command either tool
    /// runs is a `/bin/zsh` session leader (`Ss`).
    /// R1 (chal225 review): the daemon's ONE `ps` became the stat reading;
    /// its plain projection must keep the plain parser's verdict, or an
    /// unnamed tool row turns an unknown snapshot into a dead seat.
    #[test]
    fn the_plain_projection_of_a_stat_reading_keeps_the_plain_parsers_verdict() {
        // The same process table read by both doors: `pid ppid comm` and
        // `pid ppid stat comm`. An unnamed row makes the plain door unknown.
        let plain = "1 0 launchd\n90 1 -zsh\n100 90 \n";
        let stat = "1 0 Ss launchd\n90 1 Ss -zsh\n100 90 S+\n";
        assert_eq!(super::parse_table(plain), None, "the plain door: unknown");
        let reading = super::parse_stat_table(stat);
        assert!(reading.is_some(), "the stat parser keeps the row");
        assert_eq!(super::plain_table(reading.as_deref()), None);
        let plain = "1 0 launchd\n90 1 -zsh\n100 90 claude\n";
        let stat = "1 0 Ss launchd\n90 1 Ss -zsh\n100 90 S+ claude\n";
        assert!(super::parse_table(plain).is_some());
        assert_eq!(
            super::plain_table(super::parse_stat_table(stat).as_deref()),
            super::parse_table(plain)
        );
        assert_eq!(super::plain_table(None), None);
    }

    /// Another seat's tool, in another pane, is not part of this seat's
    /// chain: every machine running two codex seats has one.
    #[test]
    fn a_tool_in_another_pane_neither_joins_nor_spoils_the_seats_chain() {
        let table = "1 0 Ss launchd\n90 1 Ss -zsh\n100 90 S+ codex\n110 100 Ss cargo\n\
                     190 1 Ss -zsh\n200 190 S+ codex\n";
        let rows = super::parse_stat_table(table);
        assert_eq!(
            super::task_running(rows.as_deref(), 90, "codex"),
            Some(true)
        );
        assert_eq!(
            super::task_running(rows.as_deref(), 190, "codex"),
            Some(false)
        );
        // A tool exec-ed as the pane's own process is the chain's root.
        let execed = "1 0 Ss launchd\n90 1 Ss codex\n110 90 Ss cargo\n";
        let rows = super::parse_stat_table(execed);
        assert_eq!(
            super::task_running(rows.as_deref(), 90, "codex"),
            Some(true)
        );
    }

    /// The chain's root is its OUTERMOST member whatever order `ps` lists
    /// them in, so an unreadable row under the launcher alone stays unknown.
    #[test]
    fn the_chain_root_is_the_outermost_tool_even_when_listed_inner_first() {
        let table = "1 0 Ss launchd\n90 1 Ss -zsh\n95 100 S /opt/codex/bin/codex\n\
                     100 90 S+ codex\n110 100 ? cargo\n";
        let rows = super::parse_stat_table(table);
        assert_eq!(super::task_running(rows.as_deref(), 90, "codex"), None);
        let readable = table.replace("110 100 ? cargo", "110 100 Ss cargo");
        let rows = super::parse_stat_table(&readable);
        assert_eq!(
            super::task_running(rows.as_deref(), 90, "codex"),
            Some(true)
        );
    }

    #[test]
    fn only_a_session_leading_shell_beneath_the_tool_is_a_background_task() {
        let idle = "  1     0 Ss   /sbin/launchd\n 90     1 Ss   -zsh\n100    90 S+   claude\n\
                    101   100 S+   /bin/sh\n102   101 S+   docker\n";
        let table = super::parse_stat_table(idle).expect("measured rows parse");
        assert_eq!(super::background_task(Some(&table), 100), Some(false));
        assert_eq!(super::background_task(Some(&table), 7), None, "no tool row");
        assert_eq!(super::background_task(None, 100), None, "no table");
        let busy = format!("{idle}103   100 Ss   /bin/zsh\n104   103 S    sleep\n");
        let table = super::parse_stat_table(&busy).expect("measured rows parse");
        assert_eq!(super::background_task(Some(&table), 100), Some(true));
        let deep = format!("{idle}105   102 Ss   -bash\n");
        let table = super::parse_stat_table(&deep).expect("login shell spelling");
        assert_eq!(super::background_task(Some(&table), 100), Some(true));
        let verdict =
            |raw: &str| super::background_task(super::parse_stat_table(raw).as_deref(), 100);
        assert_eq!(
            verdict("100 90 S+\n"),
            None,
            "a tool row needs a name: an unnamed tool is unknown, never a clear tree"
        );
        assert_eq!(
            super::parse_stat_table("x 90 S+ claude\n"),
            None,
            "a row ae cannot place is no table"
        );
        assert_eq!(
            verdict("100 90 ? claude\n101 100 ? /bin/sh\n"),
            None,
            "an unknown stat on the tool or under it is unknown, never a clear tree"
        );
        assert_eq!(
            verdict("100 90 Sq claude\n"),
            None,
            "an unknown flag on the tool is unknown, never a clear tree"
        );
    }

    fn trow(proc: u32, parent: u32, comm: &str) -> Proc {
        Proc {
            pid: proc,
            ppid: parent,
            comm: comm.to_owned(),
        }
    }

    #[test]
    fn a_pane_names_one_outermost_live_tool_under_it_or_none() {
        use super::outer_tool;
        let pane = trow(10, 1, "zsh");
        let tool = trow(11, 10, "claude");
        // The claude that claude started is not the seat's.
        let own = [pane.clone(), tool.clone(), trow(12, 11, "claude")];
        assert_eq!(outer_tool(&own, 10, "claude"), Ok(11));
        // The pane itself can be the tool.
        assert_eq!(outer_tool(&[trow(10, 1, "claude")], 10, "claude"), Ok(10));
        // Another tool's row that ae cannot place does not count.
        let other = [pane.clone(), tool.clone(), trow(30, 29, "codex")];
        assert_eq!(outer_tool(&other, 10, "claude"), Ok(11));
        for (rows, why) in [
            (
                vec![pane.clone(), trow(20, 1, "claude")],
                "no live claude under the pane",
            ),
            (
                vec![pane.clone(), tool.clone(), trow(12, 10, "claude")],
                "more than one claude under the pane",
            ),
            (
                vec![pane, tool, trow(30, 29, "claude")],
                "a claude process ae cannot place",
            ),
        ] {
            assert_eq!(outer_tool(&rows, 10, "claude"), Err(why.to_owned()));
        }
        assert_eq!(
            outer_tool(&own, 10, "no-such-tool"),
            Err("unknown tool".to_owned())
        );
    }

    #[test]
    fn any_descendant_answers_busy_and_a_pidless_pane_is_never_busy() {
        let procs = vec![
            Proc {
                pid: 10,
                ppid: 1,
                comm: "bash".to_owned(),
            },
            Proc {
                pid: 11,
                ppid: 10,
                comm: "vim".to_owned(),
            },
            Proc {
                pid: 20,
                ppid: 1,
                comm: "sh".to_owned(),
            },
        ];
        assert!(
            super::has_any_descendant(&procs, Some(10)),
            "a child of the pane's shell is the pane being busy, whatever it is named"
        );
        assert!(
            !super::has_any_descendant(&procs, Some(20)),
            "a shell with no child is an IDLE shell"
        );
        // THE GAP THIS PIN GUARDS: a pane whose pid could not be read is not
        // busy, so the liveness owner still gets to refuse it as unproven and
        // say which gap. Answering "busy" would spend the gap on the wrong line.
        assert!(!super::has_any_descendant(&procs, None));
        assert!(!super::has_any_descendant(&[], Some(10)));
    }

    #[test]
    fn parses_macos_full_paths_keeping_the_command_intact() {
        // macOS right-justifies pids and `comm` is a full path.
        let raw = "  501   500 /opt/homebrew/bin/fish\n  777   501 /opt/homebrew/bin/node\n";
        let procs = parse_table(raw).expect("well-formed table parses");
        assert_eq!(
            procs,
            vec![
                Proc {
                    pid: 501,
                    ppid: 500,
                    comm: "/opt/homebrew/bin/fish".to_owned()
                },
                Proc {
                    pid: 777,
                    ppid: 501,
                    comm: "/opt/homebrew/bin/node".to_owned()
                },
            ]
        );
    }

    #[test]
    fn parses_linux_bare_truncated_comm() {
        let raw = "1 0 systemd\n501 1 fish\n";
        let procs = parse_table(raw).expect("bare comm parses");
        assert_eq!(procs.len(), 2);
        assert_eq!(procs[1].comm, "fish");
    }

    #[test]
    fn refuses_any_malformed_row_to_none() {
        // Non-numeric pid, non-numeric ppid, and a row missing the command are
        // each a strict refusal — a shifted table must not become a guess.
        assert_eq!(parse_table("notapid 0 fish\n"), None);
        assert_eq!(
            parse_table("501 fish claude\n"),
            None,
            "ppid must be numeric"
        );
        assert_eq!(
            parse_table("501 500\n"),
            None,
            "a row with no command is refused"
        );
    }

    #[test]
    fn skips_blank_trailing_lines_rather_than_refusing_them() {
        let procs = parse_table("501 1 fish\n\n   \n").expect("blank lines are not malformed");
        assert_eq!(procs.len(), 1);
    }

    #[test]
    fn finds_an_agent_running_two_hops_under_the_pane() {
        // Pane(100) -> bash(200) -> claude(300): the wrapper case the whole
        // descendant probe exists for.
        let procs = vec![
            Proc {
                pid: 100,
                ppid: 1,
                comm: "fish".to_owned(),
            },
            Proc {
                pid: 200,
                ppid: 100,
                comm: "bash".to_owned(),
            },
            Proc {
                pid: 300,
                ppid: 200,
                comm: "/opt/homebrew/bin/claude".to_owned(),
            },
        ];
        assert!(
            has_descendant_named(&procs, 100, "claude"),
            "grandchild agent is found by basename"
        );
        assert!(
            !has_descendant_named(&procs, 100, "codex"),
            "an unrelated name is not found"
        );
    }

    #[test]
    fn an_agent_under_a_different_pane_is_not_a_descendant() {
        let procs = vec![
            Proc {
                pid: 100,
                ppid: 1,
                comm: "fish".to_owned(),
            },
            Proc {
                pid: 400,
                ppid: 1,
                comm: "fish".to_owned(),
            },
            Proc {
                pid: 401,
                ppid: 400,
                comm: "claude".to_owned(),
            },
        ];
        assert!(
            !has_descendant_named(&procs, 100, "claude"),
            "another pane's agent is not ours"
        );
        assert!(has_descendant_named(&procs, 400, "claude"));
    }

    #[test]
    fn tolerates_the_opencode_exe_suffix_both_directions() {
        let procs = vec![
            Proc {
                pid: 100,
                ppid: 1,
                comm: "fish".to_owned(),
            },
            Proc {
                pid: 200,
                ppid: 100,
                comm: "opencode.exe".to_owned(),
            },
        ];
        assert!(
            has_descendant_named(&procs, 100, "opencode"),
            "opencode.exe matches roster opencode"
        );
    }

    #[test]
    fn a_ppid_cycle_cannot_loop_the_walk() {
        // Malformed: 100 and 200 are each other's parent.
        let procs = vec![
            Proc {
                pid: 100,
                ppid: 200,
                comm: "bash".to_owned(),
            },
            Proc {
                pid: 200,
                ppid: 100,
                comm: "bash".to_owned(),
            },
        ];
        assert!(
            !has_descendant_named(&procs, 100, "claude"),
            "no agent, and no infinite loop"
        );
    }

    #[test]
    fn the_snapshot_argv_is_the_cross_platform_spelling() {
        // Pinned: -A selects all processes on POSIX/GNU/BSD; the = empty header
        // suppresses titles; comm is the one field portable across both targets.
        assert_eq!(
            PsArgv::snapshot().as_args(),
            ["-A", "-o", "pid=,ppid=,comm="]
        );
    }

    #[test]
    fn descendancy_maps_none_to_unknown_and_a_snapshot_to_present_or_absent() {
        let procs = vec![
            Proc {
                pid: 100,
                ppid: 1,
                comm: "fish".to_owned(),
            },
            Proc {
                pid: 200,
                ppid: 100,
                comm: "codex".to_owned(),
            },
        ];
        assert_eq!(
            descendancy(None, 100, "codex"),
            Descendancy::Unknown,
            "no snapshot is never dead"
        );
        assert_eq!(
            descendancy(Some(&procs), 100, "codex"),
            Descendancy::Present
        );
        assert_eq!(
            descendancy(Some(&procs), 100, "claude"),
            Descendancy::Absent
        );
    }

    fn row(pid: u32, parent: u32, comm: &str) -> Proc {
        Proc {
            pid,
            ppid: parent,
            comm: comm.to_owned(),
        }
    }

    #[test]
    fn a_table_without_pid_1_is_restricted() {
        use super::restricted;
        assert!(!restricted(&[row(1, 0, "init"), row(100, 1, "bash")]));
        assert!(restricted(&[row(100, 1, "bash")]));
        assert!(restricted(&[]), "an empty table lists no pid 1");
    }

    /// Only a positive foreground group that is not the row's own, on a real
    /// terminal, is another group holding the terminal.
    #[test]
    fn a_foreign_foreground_is_a_positive_other_group_on_a_terminal() {
        use super::foreign_foreground;
        assert_eq!(foreign_foreground("217 219 pts/0\n"), Some(219));
        assert_eq!(foreign_foreground("  217   219   pts/3  "), Some(219));
        for (printed, why) in [
            ("217 217 pts/0", "the shell holds its own terminal"),
            ("217 -1 ?", "no terminal"),
            ("217 -1 pts/0", "no foreground group"),
            ("217 0 pts/0", "no foreground group"),
            ("217 219 ?", "no terminal"),
            ("217 219 ??", "no terminal"),
            ("217 219 -", "no terminal"),
            ("0 219 pts/0", "no group of its own"),
            ("217 219", "a short row"),
            ("217 219 pts/0 extra", "a long row"),
            ("x 219 pts/0", "an unparsable group"),
            ("217 y pts/0", "an unparsable foreground"),
            ("", "no row"),
        ] {
            assert_eq!(foreign_foreground(printed), None, "{why}: {printed:?}");
        }
    }

    /// What `observed_descendancy_with` reads for pane root 100 running
    /// `claude` when its terminal prints `printed`, and how many times it read
    /// that terminal.
    fn observed(
        linux: bool,
        table: Option<&[Proc]>,
        command: &str,
        printed: &'static str,
    ) -> (Descendancy, usize) {
        let reads = std::cell::Cell::new(0);
        let walk =
            super::observed_descendancy_with(linux, table, (100, "claude"), command, |pid| {
                reads.set(reads.get() + 1);
                assert_eq!(pid, 100, "the pane root's terminal is read");
                Some(printed.to_owned())
            });
        (walk, reads.get())
    }

    /// The pane root's group 100 on a terminal whose foreground is group 219.
    const FOREIGN: &str = "100 219 pts/0";

    /// The obscured reading is the conjunction of every gate: Linux, a shell
    /// or empty command, an `Absent` walk, a restricted table that lists the
    /// pane root, and a foreign foreground the table does not list. A failed
    /// read of the terminal keeps the walk's answer.
    #[test]
    fn a_pane_is_obscured_only_when_every_gate_holds() {
        let hidden = [row(100, 50, "bash")];
        assert_eq!(
            observed(true, Some(&hidden[..]), "bash", FOREIGN),
            (Descendancy::Obscured, 1)
        );
        assert_eq!(
            observed(true, Some(&hidden[..]), "", FOREIGN),
            (Descendancy::Obscured, 1),
            "an empty command is a shell's"
        );
        let failed = super::observed_descendancy_with(
            true,
            Some(&hidden[..]),
            (100, "claude"),
            "sh",
            |_| None,
        );
        assert_eq!(failed, Descendancy::Absent, "a failed read keeps the walk");
    }

    /// Each gate the host, the command or the snapshot fails keeps the walk's
    /// answer without reading the terminal at all.
    #[test]
    fn a_pane_fails_a_snapshot_gate_without_reading_its_terminal() {
        let hidden = [row(100, 50, "bash")];
        let full = [row(1, 0, "init"), row(100, 1, "bash")];
        let rootless = [row(300, 50, "bash")];
        let alive = [row(100, 50, "bash"), row(219, 100, "claude")];
        for (linux, table, command, expected, why) in [
            (
                false,
                Some(&hidden[..]),
                "bash",
                Descendancy::Absent,
                "macOS tmux names the tool itself",
            ),
            (
                true,
                Some(&hidden[..]),
                "vim",
                Descendancy::Absent,
                "a command that is no shell",
            ),
            (
                true,
                Some(&full[..]),
                "bash",
                Descendancy::Absent,
                "a table that lists pid 1",
            ),
            (
                true,
                Some(&rootless[..]),
                "bash",
                Descendancy::Absent,
                "a table that hides the pane root",
            ),
            (
                true,
                Some(&alive[..]),
                "bash",
                Descendancy::Present,
                "a walk that finds the tool",
            ),
            (true, None, "bash", Descendancy::Unknown, "no table"),
        ] {
            assert_eq!(
                observed(linux, table, command, FOREIGN),
                (expected, 0),
                "{why}"
            );
        }
    }

    /// A terminal whose foreground the table lists, or that the shell holds
    /// itself, or that has none, keeps the walk's `Absent` after one read.
    #[test]
    fn a_pane_fails_the_terminal_gate_after_one_read() {
        let hidden = [row(100, 50, "bash")];
        let visible_front = [row(100, 50, "bash"), row(219, 100, "sh")];
        for (table, printed, why) in [
            (
                &visible_front[..],
                FOREIGN,
                "a foreground group the table lists",
            ),
            (
                &hidden[..],
                "100 100 pts/0",
                "a shell that holds its own terminal",
            ),
            (&hidden[..], "100 -1 ?", "a pane with no terminal"),
        ] {
            assert_eq!(
                observed(true, Some(table), "bash", printed),
                (Descendancy::Absent, 1),
                "{why}"
            );
        }
    }

    #[test]
    fn a_caller_under_the_target_tool_is_found_and_a_cycle_does_not_hang() {
        use super::Lineage::{Broken, Clear, Under};
        // Only the edges matter here, so the rows are built by one helper:
        // the walk asks about parentage and never about a command name.
        let row = |pid, ppid| Proc {
            pid,
            ppid,
            comm: "x".to_owned(),
        };
        // The pane's shell, the seat's tool, and a process the TOOL started —
        // which is what a `reseat` run from inside the seat would be.
        let procs = vec![row(100, 1), row(200, 100), row(300, 200), row(400, 1)];
        assert_eq!(super::lineage(&procs, 100, 300), Under, "under the pane");
        assert_eq!(super::lineage(&procs, 200, 300), Under, "under the tool");
        assert_eq!(super::lineage(&procs, 100, 400), Clear, "a sibling");
        assert_eq!(super::lineage(&procs, 100, 100), Clear, "not its own");
        // A pid the table does not name cannot be placed: fail closed to a
        // BREAK rather than walk off the end of a damaged snapshot.
        assert_eq!(super::lineage(&procs, 100, 999), Broken(999));
        assert_eq!(super::lineage(&[row(50, 60)], 100, 50), Broken(60));
        // A hand-edited or damaged table can name a cycle. The visited set is
        // what makes this terminate at all.
        let cycle = vec![row(10, 11), row(11, 10)];
        assert_eq!(super::lineage(&cycle, 99, 10), Broken(10));
    }

    #[test]
    fn the_pane_names_the_harness_it_runs_by_its_tree_never_by_a_version_word() {
        use super::{Observed, observed_harness};
        use crate::tool::ToolKind;
        let row = |pid, ppid, comm: &str| Proc {
            pid,
            ppid,
            comm: comm.to_owned(),
        };
        // THE INCIDENT, as measured: tmux reads the version, `ps` the invoked
        // path, and the tool runs under the pane's shell.
        let incident = vec![
            row(100, 1, "/opt/homebrew/bin/fish"),
            row(200, 100, "/Users/x/.local/bin/claude"),
            row(300, 1, "/usr/local/bin/codex"),
        ];
        assert_eq!(
            observed_harness("2.1.274", Some(100), Some(&incident)),
            Observed::Harness(vec![ToolKind::Claude]),
            "the tree names claude; a harness under ANOTHER pane is not counted"
        );
        // No table to corroborate it: a version word is not a guess at claude.
        assert_eq!(
            observed_harness("2.1.274", Some(100), None),
            Observed::Unknown
        );
        assert_eq!(
            observed_harness("2.1.274", Some(300), Some(&[row(300, 1, "2.1.274")])),
            Observed::Unrecognised("2.1.274".to_owned())
        );
        // A foreground that IS a harness name needs no tree at all.
        assert_eq!(
            observed_harness("codex", None, None),
            Observed::Harness(vec![ToolKind::Codex])
        );
        // A tool exec'd AS the pane's own process is the pane's tree too.
        assert_eq!(
            observed_harness("x", Some(300), Some(&[row(300, 1, "/opt/grok")])),
            Observed::Harness(vec![ToolKind::Grok])
        );
        // Mixed evidence is reported whole, deduplicated, sorted by name.
        let mixed = vec![
            row(100, 1, "fish"),
            row(200, 100, "opencode.exe"),
            row(210, 200, "claude"),
            row(220, 200, "claude"),
        ];
        assert_eq!(
            observed_harness("opencode", Some(100), Some(&mixed)),
            Observed::Harness(vec![ToolKind::Claude, ToolKind::OpenCode])
        );
        // No harness anywhere: a shell is a shell, anything else is named.
        let editor = vec![row(100, 1, "fish"), row(200, 100, "vim")];
        assert_eq!(
            observed_harness("fish", Some(100), Some(&[row(100, 1, "fish")])),
            Observed::Shell
        );
        assert_eq!(
            observed_harness("vim", Some(100), Some(&editor)),
            Observed::Unrecognised("vim".to_owned())
        );
        // A tree ae could not read cannot rule a harness out, shell or not.
        assert_eq!(
            observed_harness("fish", None, Some(&editor)),
            Observed::Unknown
        );
        assert_eq!(observed_harness("vim", Some(100), None), Observed::Unknown);
        // A cycle in a damaged table terminates.
        let cycle = vec![row(10, 11, "sh"), row(11, 10, "sh")];
        assert_eq!(
            observed_harness("sh", Some(10), Some(&cycle)),
            Observed::Shell
        );
        // A harness ae cannot place is never counted as the pane's: diagnosis
        // claims only what it saw.
        let unplaced = [row(10, 1, "sh"), row(900, 850, "claude")];
        assert_eq!(
            observed_harness("sh", Some(10), Some(&unplaced)),
            Observed::Shell
        );
    }

    #[test]
    fn a_live_muse_binary_under_a_pane_recorded_muse_reads_present() {
        use super::{Observed, observed_harness};
        use crate::tool::ToolKind;
        // MEASURED 2026-09-28 (#206): the seat records `muse` while the live
        // process is the versioned `muse-bin-1.4.0-R4302.1`; `ps -o comm=`
        // reads the full path on macOS.
        let procs = vec![
            trow(100, 1, "fish"),
            trow(200, 100, "/Users/x/.local/bin/muse-bin-1.4.0-R4302.1"),
        ];
        assert_eq!(descendancy(Some(&procs), 100, "muse"), Descendancy::Present);
        assert_eq!(
            observed_harness("fish", Some(100), Some(&procs)),
            Observed::Harness(vec![ToolKind::Muse])
        );
    }

    #[test]
    fn muse_near_names_never_read_present() {
        let procs = |comm: &str| vec![trow(100, 1, "fish"), trow(200, 100, comm)];
        for near in ["musecode", "muse-binx", "muse-bin-", "muse-binary"] {
            assert_eq!(
                descendancy(Some(&procs(near)), 100, "muse"),
                Descendancy::Absent,
                "{near:?} is not the muse family"
            );
        }
        // A Linux-truncated comm keeps the digit after the prefix, so it
        // still matches.
        assert_eq!(
            descendancy(Some(&procs("muse-bin-1.4.0-")), 100, "muse"),
            Descendancy::Present
        );
    }
}
