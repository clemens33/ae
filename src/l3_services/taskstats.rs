//! `ae stats tasks`: the task records of every registered session and every
//! ended archive, in one descriptive table by configured profile, role and
//! size.
//!
//! Read-only: journals are read through capped reads and nothing is written.
//! The model and effort are the CONFIGURED launch flags a seat started with. A
//! served model stands beside them only where an observation of that launch
//! exists, and the coverage line counts the tasks that have one. No row is
//! ranked: rows follow the profile name and then the class, and nothing
//! advises.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::events::{Event, SessionKey};
use crate::json::Value;
use crate::store::{self, SourceRead};
use crate::taskrec::{self, Outcome, Role, Size, Source, Task};

/// The usage line.
pub const USAGE: &str = "Usage: ae stats tasks [--json]";
/// The largest journal one source may give.
const JOURNAL_CAP: u64 = 64 << 20;
/// The largest meta one source may give.
const META_CAP: u64 = 1 << 20;
/// The text cell of the row whose tasks name no configured profile; JSON says
/// `null`. It holds a space, which no [`cell`] of a profile name does, so no
/// configured profile can read as it.
const NO_PROFILE: &str = "(no profile)";

/// What the command was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    pub json: bool,
}

/// Parse the words after `stats`.
///
/// # Errors
///
/// The first word the grammar does not admit, or `None` for a missing view.
pub fn parse_args(tail: &[String]) -> Result<Args, Option<String>> {
    match tail {
        [] => Err(None),
        [view, ..] if view != "tasks" => Err(Some(view.clone())),
        [_] => Ok(Args { json: false }),
        [_, flag] if flag == "--json" => Ok(Args { json: true }),
        [_, extra, ..] => Err(Some(extra.clone())),
    }
}

/// One vetted journal the report reads, by path: its bytes are read, capped,
/// one journal at a time in the fold loop.
struct Journal {
    label: String,
    /// The canonical session id: lowercase, the archive census's spelling.
    session_id: Option<String>,
    source: Source,
    path: PathBuf,
}

/// Every task the sources hold, with the source facts the report states.
#[derive(Debug, Default)]
pub struct Report {
    pub tasks: Vec<(String, Task)>,
    pub registered: usize,
    pub archived: usize,
    pub unreadable: Vec<String>,
    pub unparsed: usize,
}

/// Read every registered session under `root` (running or stopped) and every
/// ended archive, and fold their tasks. A session id seen in both counts once,
/// from the registered source.
#[must_use]
pub fn read(root: &Path) -> Report {
    let mut report = Report::default();
    let mut unreadable = Vec::new();
    let census = registered(root, &mut unreadable);
    let archived = ended(root, &census, &mut unreadable);
    let mut journals = census.journals;
    journals.extend(archived);
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for journal in journals {
        let read = store::read_capped(&journal.path, JOURNAL_CAP);
        let text = match text_of(read.map(SourceRead::complete)) {
            Ok(text) => text,
            Err(why) => {
                unreadable.push(format!("{} ({why})", journal.label));
                continue;
            }
        };
        match journal.source {
            Source::Registered => report.registered += 1,
            Source::Ended => report.archived += 1,
        }
        let mut events = Vec::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match Event::parse_line(line) {
                Ok(event) => events.push(event),
                Err(_) => report.unparsed += 1,
            }
        }
        let id = journal.session_id.clone().unwrap_or_default();
        let session = SessionKey::new(&journal.label, &id);
        for read in taskrec::fold(&events, session, journal.source) {
            let key = (
                journal
                    .session_id
                    .clone()
                    .unwrap_or_else(|| journal.label.clone()),
                read.task.id.clone(),
            );
            if seen.insert(key) {
                report.tasks.push((journal.label.clone(), read.task));
            }
        }
    }
    report.unreadable = unreadable;
    report
}

fn text_of(read: Result<SourceRead, store::Oversized>) -> Result<String, String> {
    match read {
        Ok(SourceRead::Ready(bytes)) => {
            String::from_utf8(bytes).map_err(|_| "not UTF-8".to_owned())
        }
        Ok(SourceRead::Absent) => Ok(String::new()),
        Ok(SourceRead::Invalid(what)) => Err(format!("journal is {what}")),
        Ok(SourceRead::Unreadable(why)) => Err(why),
        Err(store::Oversized) => Err("journal over the read cap".to_owned()),
    }
}

/// The bytes of a meta file, every failure named.
fn meta_bytes(path: &Path) -> Result<Vec<u8>, String> {
    match store::read_capped(path, META_CAP) {
        Ok(SourceRead::Ready(bytes)) => Ok(bytes),
        Ok(SourceRead::Absent) => Err("no meta".to_owned()),
        Ok(SourceRead::Invalid(what)) => Err(format!("meta is {what}")),
        Ok(SourceRead::Unreadable(why)) => Err(why),
        Err(store::Oversized) => Err("meta over the read cap".to_owned()),
    }
}

/// The sole value of `key` in a meta, `None` when absent or repeated.
fn meta_value(bytes: &[u8], key: &str) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut found = text.lines().filter_map(|line| line.strip_prefix(key));
    let value = found.next()?;
    found.next().is_none().then(|| value.to_owned())
}

/// The registered sessions, and whether their census is whole: a session
/// directory whose incarnation cannot be read is listed unreadable, and then no
/// archive can be proved ended.
struct Census {
    journals: Vec<Journal>,
    ids: BTreeSet<String>,
    whole: bool,
}

fn registered(root: &Path, unreadable: &mut Vec<String>) -> Census {
    let roots = crate::inventory::Roots::under(root);
    let mut census = Census {
        journals: Vec::new(),
        ids: BTreeSet::new(),
        whole: true,
    };
    match store::node_meta(roots.sessions()) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => return census,
        Ok(node) if node.is_dir() && !node.file_type().is_symlink() => {}
        Ok(_) => {
            unreadable.push("sessions (no directory)".to_owned());
            census.whole = false;
            return census;
        }
        Err(why) => {
            unreadable.push(format!("sessions ({why})"));
            census.whole = false;
            return census;
        }
    }
    let paths = match crate::archive::read_entries(roots.sessions()) {
        Ok(paths) => paths,
        Err(why) => {
            unreadable.push(format!("sessions ({why})"));
            census.whole = false;
            return census;
        }
    };
    let mut fail = |label: String, why: String, census: &mut Census| {
        unreadable.push(format!("{label} ({why})"));
        census.whole = false;
    };
    for dir in paths {
        let name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        match store::node_meta(&dir) {
            Ok(node) if node.is_dir() && !node.file_type().is_symlink() => {}
            Ok(_) => {
                fail(name, "no directory".to_owned(), &mut census);
                continue;
            }
            Err(why) => {
                fail(name, why.to_string(), &mut census);
                continue;
            }
        }
        let meta = match meta_bytes(&dir.join(store::META)) {
            Ok(meta) => meta,
            Err(why) => {
                fail(name, why, &mut census);
                continue;
            }
        };
        let Some(id) = meta_value(&meta, "session_id=")
            .map(|id| crate::archive::canonical_uuid(&id))
            .filter(|id| !id.is_empty())
        else {
            fail(name, "no single valid session id".to_owned(), &mut census);
            continue;
        };
        census.ids.insert(id.clone());
        census.journals.push(Journal {
            session_id: Some(id),
            path: dir.join(store::EVENTS),
            label: name,
            source: Source::Registered,
        });
    }
    census.journals.sort_by(|a, b| a.label.cmp(&b.label));
    census
}

/// A validation read: capped like every read of this view.
fn checked(path: &Path) -> io::Result<Vec<u8>> {
    match store::read_capped(path, JOURNAL_CAP) {
        Ok(SourceRead::Ready(bytes)) => Ok(bytes),
        Ok(SourceRead::Absent) => Err(io::ErrorKind::NotFound.into()),
        Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => Err(io::Error::other(why)),
        Err(store::Oversized) => Err(io::Error::other("over the read cap")),
    }
}

fn ended(root: &Path, census: &Census, unreadable: &mut Vec<String>) -> Vec<Journal> {
    let kept = match crate::archive::kept_archives(root) {
        Ok(kept) => kept,
        Err(why) => {
            unreadable.push(format!("archives ({why})"));
            return Vec::new();
        }
    };
    if kept.is_empty() {
        return Vec::new();
    }
    if !census.whole {
        unreadable.push(format!(
            "{} archive(s) (registration census incomplete)",
            kept.len()
        ));
        return Vec::new();
    }
    let mut journals = Vec::new();
    for archive in kept {
        if archive.claimed || census.ids.contains(&archive.id) {
            continue;
        }
        let path: PathBuf =
            match crate::archive::validated_journal(&archive.path, &archive.id, &mut checked) {
                Ok(path) => path,
                Err(why) => {
                    unreadable.push(format!("archive {} ({why})", archive.id));
                    continue;
                }
            };
        let name = match meta_bytes(&archive.path.join(store::META)) {
            Ok(bytes) => meta_value(&bytes, "source_session="),
            Err(why) => {
                unreadable.push(format!("archive {} ({why})", archive.id));
                continue;
            }
        };
        journals.push(Journal {
            label: name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| archive.id.clone()),
            session_id: Some(archive.id.clone()),
            source: Source::Ended,
            path,
        });
    }
    journals
}

/// What one row aggregates: the first segment's configured profile and the
/// task's class.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Group {
    pub profile: Option<String>,
    pub role: Role,
    pub size: Size,
}

/// The aggregate of one group.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Row {
    pub tasks: usize,
    pub outcomes: BTreeMap<Outcome, usize>,
    /// Durations in whole seconds, sorted.
    pub durations: Vec<i64>,
}

impl Row {
    /// The arithmetic median: the middle value, or the mean of the two middle
    /// values floored to whole seconds.
    #[must_use]
    pub fn median(&self) -> Option<i64> {
        let n = self.durations.len();
        match n {
            0 => None,
            _ if n % 2 == 1 => self.durations.get(n / 2).copied(),
            _ => {
                let (low, high) = (self.durations.get(n / 2 - 1)?, self.durations.get(n / 2)?);
                Some((low + high).div_euclid(2))
            }
        }
    }

    fn count(&self, outcome: Outcome) -> usize {
        self.outcomes.get(&outcome).copied().unwrap_or(0)
    }
}

/// The coverage facts over every task.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub tasks: usize,
    pub without_profile: usize,
    pub model_unknown: usize,
    pub effort_unknown: usize,
    pub incomplete: usize,
    pub clock_skewed: usize,
    pub reseated: usize,
    /// The tasks with a served model on any segment.
    pub served_observed: usize,
    /// The tasks whose role or size is unclassified.
    pub unclassified: usize,
}

/// The rows by [`Group`], and the coverage facts.
#[must_use]
pub fn aggregate(tasks: &[(String, Task)]) -> (BTreeMap<Group, Row>, Coverage) {
    let mut rows: BTreeMap<Group, Row> = BTreeMap::new();
    let mut coverage = Coverage::default();
    for (_, task) in tasks {
        let profile = task
            .segments
            .first()
            .and_then(|segment| segment.profile.clone());
        coverage.tasks += 1;
        coverage.without_profile += usize::from(profile.is_none());
        let lacks = |flag: fn(&taskrec::Segment) -> &taskrec::Flag| {
            task.incomplete
                || task
                    .segments
                    .iter()
                    .any(|segment| flag(segment).value().is_none())
        };
        coverage.model_unknown += usize::from(lacks(|segment| &segment.model));
        coverage.effort_unknown += usize::from(lacks(|segment| &segment.effort));
        coverage.incomplete += usize::from(task.incomplete);
        coverage.clock_skewed += usize::from(task.clock_skewed());
        coverage.reseated += usize::from(task.segments.len() > 1);
        coverage.served_observed +=
            usize::from(task.segments.iter().any(|segment| segment.served.is_some()));
        coverage.unclassified +=
            usize::from(task.role == Role::Unclassified || task.size == Size::Unclassified);
        let group = Group {
            profile,
            role: task.role,
            size: task.size,
        };
        let row = rows.entry(group).or_default();
        row.tasks += 1;
        *row.outcomes.entry(task.outcome).or_default() += 1;
        row.durations.extend(task.duration());
    }
    for row in rows.values_mut() {
        row.durations.sort_unstable();
    }
    (rows, coverage)
}

/// Whole seconds as `26s`, `4m05s` or `2h07m`.
#[must_use]
pub fn span(seconds: i64) -> String {
    match seconds {
        ..60 => format!("{seconds}s"),
        60..3600 => format!("{}m{:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h{:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// A cell safe for one table line: no control characters, no whitespace.
fn cell(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || c.is_whitespace() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// The rows in report order: by profile name, the rows of no profile last, and
/// within a profile by role and then size, as their words are declared.
fn ordered(rows: &BTreeMap<Group, Row>) -> Vec<(&Group, &Row)> {
    let mut ordered: Vec<_> = rows.iter().collect();
    ordered.sort_by_key(|(group, _)| group.profile.is_none());
    ordered
}

/// The padded table of the rows, header first.
fn table_text(rows: &BTreeMap<Group, Row>) -> String {
    let header = [
        "PROFILE",
        "ROLE",
        "SIZE",
        "TASKS",
        "DONE",
        "CANCELLED",
        "UNFINISHED",
        "OPEN",
        "MEDIAN",
        "RANGE",
    ];
    let mut table: Vec<Vec<String>> = vec![header.iter().map(|h| (*h).to_owned()).collect()];
    for (group, row) in ordered(rows) {
        let (median, range) = match (row.median(), row.durations.first(), row.durations.last()) {
            (Some(median), Some(low), Some(high)) => {
                (span(median), format!("{}–{}", span(*low), span(*high)))
            }
            _ => ("-".to_owned(), "-".to_owned()),
        };
        table.push(vec![
            group
                .profile
                .as_deref()
                .map_or_else(|| NO_PROFILE.to_owned(), cell),
            group.role.word().to_owned(),
            group.size.word().to_owned(),
            row.tasks.to_string(),
            row.count(Outcome::Done).to_string(),
            row.count(Outcome::Cancelled).to_string(),
            row.count(Outcome::Unfinished).to_string(),
            row.count(Outcome::Open).to_string(),
            median,
            range,
        ]);
    }
    let widths: Vec<usize> = (0..header.len())
        .map(|col| {
            table
                .iter()
                .map(|row| row.get(col).map_or(0, |text| text.chars().count()))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in &table {
        let mut line = String::new();
        for (col, text) in row.iter().enumerate() {
            if col + 1 == row.len() {
                line.push_str(text);
            } else {
                let width = widths.get(col).copied().unwrap_or(0);
                let pad = width.saturating_sub(text.chars().count()) + 2;
                line.push_str(text);
                line.push_str(&" ".repeat(pad));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// The text report.
#[must_use]
pub fn render_text(report: &Report) -> String {
    let (rows, coverage) = aggregate(&report.tasks);
    let mut out = table_text(&rows);
    let _ = writeln!(out, "reseated while open: {}", coverage.reseated);
    let _ = writeln!(
        out,
        "coverage: {} task(s); without configured profile: {}; configured model unknown: {}; \
         configured effort unknown: {}; attribution incomplete: {}; served model observed {} of {}; \
         unclassified: {}; clock-skewed: {}",
        coverage.tasks,
        coverage.without_profile,
        coverage.model_unknown,
        coverage.effort_unknown,
        coverage.incomplete,
        coverage.served_observed,
        coverage.tasks,
        coverage.unclassified,
        coverage.clock_skewed
    );
    let unreadable = if report.unreadable.is_empty() {
        "0 unreadable".to_owned()
    } else {
        format!(
            "{} unreadable ({})",
            report.unreadable.len(),
            report
                .unreadable
                .iter()
                .map(|label| label.replace(char::is_control, " "))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let _ = writeln!(
        out,
        "sources: {} registered, {} archived, {unreadable}, lines not parsed: {}",
        report.registered, report.archived, report.unparsed
    );
    match report.tasks.iter().map(|(_, task)| task.opened).min() {
        Some(at) => {
            let day = at.to_string();
            let _ = writeln!(out, "history from {}", day.get(..10).unwrap_or_default());
        }
        None => out.push_str("history: no assignments recorded\n"),
    }
    out
}

fn segment_json(segment: &taskrec::Segment) -> Value {
    let mut members: Vec<(&str, Value)> = Vec::new();
    for (key, value) in [
        ("launch", &segment.launch),
        ("profile", &segment.profile),
        ("tool", &segment.tool),
    ] {
        if let Some(value) = value {
            members.push((key, Value::str(value.as_str())));
        }
    }
    for (key, state, flag) in [
        ("configured_model", "configured_model_state", &segment.model),
        (
            "configured_effort",
            "configured_effort_state",
            &segment.effort,
        ),
    ] {
        if let Some(value) = flag.value() {
            members.push((key, Value::str(value)));
        }
        members.push((state, Value::str(flag.state())));
    }
    if let Some(served) = &segment.served {
        members.push(("served_model", Value::str(served.model.as_str())));
        if let Some(source) = &served.source {
            members.push(("served_source", Value::str(source.as_str())));
        }
    }
    Value::obj(members)
}

fn task_json(session: &str, task: &Task) -> Value {
    let mut members: Vec<(&str, Value)> = vec![
        ("session", Value::str(session)),
        ("id", Value::str(task.id.as_str())),
        (
            "producer",
            Value::obj([
                ("name", Value::str(task.producer.as_str())),
                ("slot", Value::str(task.slot.as_str())),
            ]),
        ),
        ("spawner", Value::str(task.spawner.as_str())),
        ("role", Value::str(task.role.word())),
        ("size", Value::str(task.size.word())),
        ("opened_at", Value::str(task.opened.to_string())),
    ];
    if let Some(at) = task.terminal {
        members.push(("terminal_at", Value::str(at.to_string())));
    }
    if let Some(seconds) = task.duration() {
        members.push(("duration_seconds", Value::Num(seconds)));
    }
    members.push(("outcome", Value::str(task.outcome.word())));
    if let Some(reason) = &task.reason {
        members.push(("reason", Value::str(reason.as_str())));
    }
    if let Some(ended) = task.ended {
        members.push(("ended", Value::str(ended.word())));
    }
    members.push((
        "segments",
        Value::Arr(task.segments.iter().map(segment_json).collect()),
    ));
    members.push(("attribution_incomplete", Value::Bool(task.incomplete)));
    Value::obj(members)
}

/// The JSON report: every task, the rows of `profiles` (one per [`Group`]) and
/// the coverage facts.
#[must_use]
pub fn render_json(report: &Report) -> String {
    let (rows, coverage) = aggregate(&report.tasks);
    let count = |n: usize| Value::Num(i64::try_from(n).unwrap_or(i64::MAX));
    let profiles = ordered(&rows)
        .into_iter()
        .map(|(group, row)| {
            let profile = group.profile.as_deref();
            let mut members: Vec<(&str, Value)> = vec![
                ("profile", profile.map_or(Value::Null, Value::str)),
                ("role", Value::str(group.role.word())),
                ("size", Value::str(group.size.word())),
                ("tasks", count(row.tasks)),
                ("done", count(row.count(Outcome::Done))),
                ("cancelled", count(row.count(Outcome::Cancelled))),
                ("unfinished", count(row.count(Outcome::Unfinished))),
                ("open", count(row.count(Outcome::Open))),
            ];
            if let (Some(median), Some(low), Some(high)) =
                (row.median(), row.durations.first(), row.durations.last())
            {
                members.push(("median_seconds", Value::Num(median)));
                members.push(("min_seconds", Value::Num(*low)));
                members.push(("max_seconds", Value::Num(*high)));
            }
            Value::obj(members)
        })
        .collect();
    let value = Value::obj([
        (
            "tasks",
            Value::Arr(
                report
                    .tasks
                    .iter()
                    .map(|(session, task)| task_json(session, task))
                    .collect(),
            ),
        ),
        ("profiles", Value::Arr(profiles)),
        (
            "coverage",
            Value::obj([
                ("tasks", count(coverage.tasks)),
                (
                    "without_configured_profile",
                    count(coverage.without_profile),
                ),
                ("configured_model_unknown", count(coverage.model_unknown)),
                ("configured_effort_unknown", count(coverage.effort_unknown)),
                ("attribution_incomplete", count(coverage.incomplete)),
                ("served_model_observed", count(coverage.served_observed)),
                ("unclassified", count(coverage.unclassified)),
                ("clock_skewed", count(coverage.clock_skewed)),
                ("reseated_while_open", count(coverage.reseated)),
            ]),
        ),
        (
            "sources",
            Value::obj([
                ("registered", count(report.registered)),
                ("archived", count(report.archived)),
                (
                    "unreadable",
                    Value::Arr(
                        report
                            .unreadable
                            .iter()
                            .map(|label| Value::str(label.as_str()))
                            .collect(),
                    ),
                ),
                ("lines_not_parsed", count(report.unparsed)),
            ]),
        ),
    ]);
    let mut text = value.render();
    text.push('\n');
    text
}

/// `ae stats <tail>` under the state root `root`.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub fn run(
    root: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let args = match parse_args(tail) {
        Ok(args) => args,
        Err(word) => {
            if let Some(word) = word {
                writeln!(err, "ae stats: unknown argument: {word}")?;
            }
            writeln!(err, "{USAGE}")?;
            return Ok(crate::state::EXIT_USAGE);
        }
    };
    let report = read(root);
    if args.json {
        out.write_all(render_json(&report).as_bytes())?;
    } else {
        out.write_all(render_text(&report).as_bytes())?;
    }
    Ok(0)
}

#[cfg(test)]
#[path = "taskstats/tests.rs"]
mod tests;
