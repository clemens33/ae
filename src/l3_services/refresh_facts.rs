//! What `ae refresh` decides without touching a pane: the words of a refusal
//! and of a failure, its journal rows, the strict reading of a seat at rest,
//! and the vendor record that proves a compaction.

use crate::deliver::PromptRead;
use crate::deliver::region::Occupancy;
use crate::harness_state::{self, HarnessState};
use crate::json::Value;
use crate::time::Timestamp;
use crate::tool::{RefreshReads, ToolKind};
use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

/// The action of every journal row a refresh writes.
pub(crate) const ACTION: &str = "seat-refresh";

/// Why a refresh refused before it stopped anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    Caller,
    Uuid,
    Seat,
    CompactLock,
    TurnLock,
    Watchdog,
    NoConversation,
    Overflow,
    Proof,
    Current,
    Tool,
    WorkDir,
    StartMarker,
    Store,
    Working,
    Prompt,
    Limit,
    Draft,
    Busy,
    Background,
    Footer,
    UnknownFrame,
    ClientActivity,
    /// The first journal row could not be written.
    Journal,
}

impl Refusal {
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::Uuid => "uuid",
            Self::Seat => "seat",
            Self::CompactLock => "compact-lock",
            Self::TurnLock => "turn-lock",
            Self::Watchdog => "watchdog",
            Self::NoConversation => "no-conversation",
            Self::Overflow => "overflow",
            Self::Proof => "proof",
            Self::Current => "current",
            Self::Tool => "tool",
            Self::WorkDir => "work-dir",
            Self::StartMarker => "start-marker",
            Self::Store => "store",
            Self::Working => "working",
            Self::Prompt => "prompt",
            Self::Limit => "limit",
            Self::Draft => "draft",
            Self::Busy => "busy",
            Self::Background => "background",
            Self::Footer => "footer",
            Self::UnknownFrame => "unknown-frame",
            Self::ClientActivity => "client-activity",
            Self::Journal => "journal",
        }
    }
}

/// One refusal: its category and what a human reads after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(crate) why: Refusal,
    pub(crate) detail: String,
}

impl Refused {
    pub(crate) fn new(why: Refusal, detail: impl Into<String>) -> Self {
        Self {
            why,
            detail: detail.into(),
        }
    }

    /// The one line a refused refresh prints.
    pub(crate) fn line(&self) -> String {
        format!(
            "ae refresh: refused ({}): {}",
            self.why.word(),
            one_line(&self.detail)
        )
    }
}

/// Why a refresh ended after its `stopping` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    StrictRecord,
    RespawnRefused,
    StartRefused,
    NotResumed,
    Journal,
    NotReady,
    CheckpointTimeout,
    Drift,
    NotIdle,
    Store,
    NotDispatched,
    NoCompactionRecord,
    ConfigChanged,
    Exposed,
    ProofWrite,
}

impl Fault {
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::StrictRecord => "strict-record",
            Self::RespawnRefused => "respawn-refused",
            Self::StartRefused => "start-refused",
            Self::NotResumed => "not-resumed",
            Self::Journal => "journal",
            Self::NotReady => "not-ready",
            Self::CheckpointTimeout => "checkpoint-timeout",
            Self::Drift => "drift",
            Self::NotIdle => "not-idle",
            Self::Store => "store",
            Self::NotDispatched => "not-dispatched",
            Self::NoCompactionRecord => "no-compaction-record",
            Self::ConfigChanged => "config-changed",
            Self::Exposed => "exposed",
            Self::ProofWrite => "proof-write",
        }
    }
}

/// One fault with its detail, as the journal's `reason` spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    pub(crate) why: Fault,
    pub(crate) detail: String,
}

impl Failed {
    pub(crate) fn new(why: Fault, detail: impl Into<String>) -> Self {
        Self {
            why,
            detail: detail.into(),
        }
    }

    pub(crate) fn reason(&self) -> String {
        format!("{}: {}", self.why.word(), one_line(&self.detail))
    }
}

/// `text` as one line that is never empty.
fn one_line(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown = crate::evidence::inert(&words);
    if shown.is_empty() {
        "no detail".to_owned()
    } else {
        shown
    }
}

/// One step of a refresh, as its journal row names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Stopping,
    Refused,
    Resumed,
    ResumeFailed,
    Compacting,
    Done,
    Failed,
}

impl Phase {
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Stopping => "stopping",
            Self::Refused => "refused",
            Self::Resumed => "resumed",
            Self::ResumeFailed => "resume-failed",
            Self::Compacting => "compacting",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    /// Whether the row named `word` ends its run.
    fn ends(word: &[u8]) -> bool {
        [Self::Refused, Self::ResumeFailed, Self::Done, Self::Failed]
            .iter()
            .any(|phase| phase.word().as_bytes() == word)
    }
}

/// What every row of one run says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) id: String,
    pub(crate) actor: String,
    pub(crate) slot: String,
    pub(crate) session: String,
    pub(crate) uuid: String,
    pub(crate) launch: String,
    pub(crate) conversation: String,
}

/// What one row adds to its [`Run`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Facts<'a> {
    /// The start the row is about.
    pub(crate) start: Option<&'a str>,
    /// The render the resumed start was handed.
    pub(crate) handed: Option<&'a str>,
    pub(crate) reason: Option<&'a str>,
}

impl Run {
    /// One journal line, its newline included. Empty members are left out.
    pub(crate) fn row(&self, ts: Timestamp, phase: Phase, facts: Facts<'_>) -> String {
        let ts = ts.to_string();
        let summary = format!("{} {}", phase.word(), self.slot);
        let members = [
            ("ts", ts.as_str()),
            ("actor", &self.actor),
            ("action", ACTION),
            ("ref", &self.id),
            ("summary", &summary),
            ("run", &self.id),
            ("phase", phase.word()),
            ("target_slot", &self.slot),
            ("target_session", &self.session),
            ("target_session_id", &self.uuid),
            ("launch", &self.launch),
            ("start", facts.start.unwrap_or_default()),
            ("conversation", &self.conversation),
            ("handed", facts.handed.unwrap_or_default()),
            ("reason", facts.reason.unwrap_or_default()),
        ];
        let kept = members
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| (key.to_owned(), Value::Str(value.to_owned())))
            .collect();
        let mut line = Value::Obj(kept).render();
        line.push('\n');
        line
    }
}

/// The newest run of `slot` in the journal `events` that has no end row, with
/// the last phase it recorded.
pub(crate) fn unfinished(events: &[u8], slot: &str) -> Option<(String, String)> {
    let mut last = None;
    for raw in crate::event_text::read_lines(events) {
        let Some(line) = crate::event_text::event_line(raw) else {
            continue;
        };
        let member = |key| crate::event_text::member(line, key);
        if member("action").value() != Some(ACTION.as_bytes())
            || member("target_slot").value() != Some(slot.as_bytes())
        {
            continue;
        }
        let text = |key| {
            member(key)
                .value()
                .map(|value| String::from_utf8_lossy(value).into_owned())
                .unwrap_or_default()
        };
        last = Some((text("run"), text("phase")));
    }
    last.filter(|(_, phase)| !Phase::ends(phase.as_bytes()))
}

/// The strict record `before` with `line` in it, whose other lines stay.
pub(crate) fn with_line(before: &[u8], line: &str) -> Vec<u8> {
    let mut next = before.to_vec();
    if next
        .split(|byte| *byte == b'\n')
        .any(|held| held == line.as_bytes())
    {
        return next;
    }
    if next.last().is_some_and(|byte| *byte != b'\n') {
        next.push(b'\n');
    }
    next.extend_from_slice(line.as_bytes());
    next.push(b'\n');
    next
}

/// The strict record of `slot`; an absent one has no line.
pub(crate) fn strict_record(dir: &std::path::Path, slot: &str) -> Result<Vec<u8>, String> {
    let path = crate::run::must_resume_marker(dir, slot);
    match crate::store::read_nofollow_capped(&path, crate::run::MUST_RESUME_CAP) {
        Ok(crate::store::SourceRead::Absent) => Ok(Vec::new()),
        Ok(crate::store::SourceRead::Ready(bytes)) => Ok(bytes),
        Err(crate::store::Oversized) => Err(format!("{} is too long", path.display())),
        Ok(crate::store::SourceRead::Invalid(why) | crate::store::SourceRead::Unreadable(why)) => {
            Err(format!("{} cannot be used ({why})", path.display()))
        }
    }
}

/// The strict record `held` without `line`, whose other lines stay.
pub(crate) fn without_line(held: &[u8], line: &str) -> Vec<u8> {
    held.split_inclusive(|byte| *byte == b'\n')
        .filter(|held| held.strip_suffix(b"\n").unwrap_or(held) != line.as_bytes())
        .flatten()
        .copied()
        .collect()
}

/// Whether the newest record in `events` of start `start`
/// (`<slot>:<launch>:<pid>:<identity>`) says that it resumed conversation `id`
/// exactly.
pub(crate) fn chose_resume(events: &[u8], start: &str, id: &str) -> bool {
    let key = start.splitn(4, ':').take(3).collect::<Vec<_>>().join(":");
    String::from_utf8_lossy(events)
        .lines()
        .filter_map(|line| crate::events::Event::parse_line(line).ok())
        .filter_map(|event| crate::conversation::decode(&event)?.ok())
        .rfind(|record| record.start_key == key)
        .is_some_and(|record| {
            record.start == crate::conversation::Start::Resumed && record.id == id
        })
}

/// Whether no client that views `pane` gave it input since `began`, epoch
/// seconds. A client whose input cannot be read may just have typed.
///
/// # Errors
///
/// The clients could not be read, or one may have typed.
pub(crate) fn untouched(
    clients: Option<&[crate::tmux::ObservedClient]>,
    pane: &str,
    began: i64,
) -> Result<(), Refused> {
    let Some(clients) = clients else {
        return Err(Refused::new(
            Refusal::ClientActivity,
            "ae cannot read the clients that view the pane",
        ));
    };
    let typed = clients
        .iter()
        .filter(|client| client.pane == pane)
        .any(|client| {
            client
                .activity
                .is_none_or(|at| i64::try_from(at).unwrap_or(i64::MAX) >= began)
        });
    if typed {
        return Err(Refused::new(
            Refusal::ClientActivity,
            "a client that views the pane may have typed since this command began",
        ));
    }
    Ok(())
}

// ---- the seat at rest ------------------------------------------------------

/// One reading of the seat's screen.
#[derive(Debug, Clone)]
pub(crate) struct Look {
    pub(crate) tool: ToolKind,
    pub(crate) binary: String,
    /// The visible rows as plain text.
    pub(crate) screen: String,
    pub(crate) state: HarnessState,
    /// What the styled capture shows in the input box.
    pub(crate) input: Occupancy,
    pub(crate) prompt: PromptRead,
}

/// Whether `look` proves a seat at rest: no prompt, no limit notice, no draft,
/// no turn, no background process, and a footer of measured parts only.
///
/// # Errors
///
/// The first of these that does not hold, in this order.
pub(crate) fn quiet(look: &Look) -> Result<(), Refused> {
    blocked(look)?;
    let below = Footer::of(look);
    if codex_terminals(look) || below == Footer::Background {
        return Err(Refused::new(
            Refusal::Background,
            "a background process of the seat still runs, and a restart would end it",
        ));
    }
    if let Footer::Unknown(row) = below {
        return Err(Refused::new(
            Refusal::Footer,
            format!("the footer below the input box is not one ae has measured: {row}"),
        ));
    }
    if look.state == HarnessState::Idle {
        Ok(())
    } else {
        Err(Refused::new(
            Refusal::UnknownFrame,
            "ae cannot prove from the frame that the seat is idle",
        ))
    }
}

/// Whether the seat of `look` can take a checkpoint request: its input box is
/// drawn and empty, and nothing on the screen waits for a human or works. The
/// rest of the frame may be unknown, because a resumed seat draws its start
/// notices there.
///
/// # Errors
///
/// What holds the box.
pub(crate) fn input_ready(look: &Look) -> Result<(), Refused> {
    blocked(look)?;
    if look.input == Occupancy::Idle || look.state == HarnessState::Idle {
        Ok(())
    } else {
        Err(Refused::new(
            Refusal::UnknownFrame,
            "the seat draws no input box that ae can read",
        ))
    }
}

/// What forbids any input: a prompt, a limit, a draft or a running turn.
fn blocked(look: &Look) -> Result<(), Refused> {
    let refuse = |why, detail: &str| Err(Refused::new(why, detail));
    if let PromptRead::Drawn(prompt) = &look.prompt
        && prompt.kind == crate::watchdog::DialogKind::AccountSession
    {
        return refuse(
            Refusal::Prompt,
            "the seat shows the account-consent dialog, which only a human may answer",
        );
    }
    if matches!(look.prompt, PromptRead::Drawn(_)) || codex_recap(look) {
        return refuse(
            Refusal::Prompt,
            "the seat shows a prompt that only a human may answer",
        );
    }
    if crate::watchdog::limit_notice(&look.screen, &look.binary).is_some()
        || harness_state::auto_continue_armed(&look.screen, look.tool)
        || harness_state::claude_limit_footer_live(&look.screen, look.tool)
    {
        return refuse(
            Refusal::Limit,
            "the seat shows a usage limit of its vendor, or continues on its own after one",
        );
    }
    // The styled reading tells a placeholder from a draft, so the plain one
    // decides only where the first finds no box.
    if look.input == Occupancy::Occupied
        || look.input == Occupancy::Unreadable
            && harness_state::has_human_draft(&look.screen, look.tool)
    {
        return refuse(
            Refusal::Draft,
            "the input box holds text that was not sent, and a restart would lose it",
        );
    }
    if look.state.is_busy() || matches!(look.prompt, PromptRead::CodexServiceWait) {
        return refuse(Refusal::Busy, "a turn is running");
    }
    if matches!(look.prompt, PromptRead::Unreadable) {
        return refuse(Refusal::UnknownFrame, "ae could not read the pane");
    }
    Ok(())
}

/// The rows of Codex's yearly recap menu, which it draws at a start above its
/// input box (measured 2026-12-22, 0.179.0). Both rows also name the year.
const CODEX_RECAP: [&str; 2] = [" Codex Recap", "Don’t ask again for "];

fn codex_recap(look: &Look) -> bool {
    look.tool.refresh_reads() == RefreshReads::StatusLine
        && CODEX_RECAP
            .iter()
            .all(|row| look.screen.lines().any(|line| line.contains(row)))
}

/// Whether the row directly over Codex's input box, blank rows aside, says that
/// background terminals run. Its tail is cut on a narrow pane, so only its head
/// counts. The same words anywhere higher are the transcript.
fn codex_terminals(look: &Look) -> bool {
    if look.tool.refresh_reads() != RefreshReads::StatusLine {
        return false;
    }
    let Some(prompt) = harness_state::codex_prompt_line(&look.screen) else {
        return false;
    };
    let rows: Vec<&str> = look.screen.lines().take(prompt).map(str::trim).collect();
    rows.iter()
        .rev()
        .find(|row| !row.is_empty() && !harness_state::claude_border(row))
        .and_then(|row| count_of(row))
        .is_some_and(|rest| rest.starts_with("background terminal"))
}

/// What follows the leading count of `text`, when it starts with one.
fn count_of(text: &str) -> Option<&str> {
    let (count, rest) = text.split_once(' ')?;
    (!count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())).then_some(rest)
}

/// What the rows below the input box prove.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Footer {
    /// No input box was found, so there is no footer to read.
    NoBox,
    Measured,
    Background,
    /// The first row, or the part of one, that no measured footer has.
    Unknown(String),
}

/// The mode a Claude seat may show at rest.
const CLAUDE_MODES: [&str; 4] = [
    "⏵⏵ bypass permissions on (shift+tab to cycle)",
    "⏵⏵ bypass permissions on",
    "⏵⏵ auto mode on (shift+tab to cycle)",
    "⏸ manual mode on",
];

/// What may follow the mode, or stand in Codex's last row.
const HINTS: [&str; 5] = [
    "← for agents",
    "/diff to hide diff",
    "? for shortcuts",
    "f2",
    "f2 to view",
];

impl Footer {
    fn of(look: &Look) -> Self {
        match look.tool.refresh_reads() {
            RefreshReads::ModeRow => Self::claude(&look.screen),
            RefreshReads::StatusLine => Self::codex(&look.screen),
            RefreshReads::None => Self::Unknown("no footer of this tool is measured".to_owned()),
        }
    }

    /// Claude draws the owner's own status row and one mode row. The mode row
    /// names what runs in the background.
    fn claude(screen: &str) -> Self {
        let rows = harness_state::claude_rows(screen);
        let Some(prompt) = rows.iter().rposition(|row| row.starts_with('❯')) else {
            return Self::NoBox;
        };
        let Some(lower) = rows[prompt..]
            .iter()
            .position(|row| harness_state::claude_border(row.trim()))
        else {
            return Self::NoBox;
        };
        let below: Vec<&str> = rows[prompt + lower + 1..]
            .iter()
            .map(|row| row.trim())
            .filter(|row| !row.is_empty())
            .collect();
        let parts = |row: &str| row.split(" · ").map(str::to_owned).collect::<Vec<_>>();
        if below.iter().any(|row| {
            row.starts_with(['⏵', '⏸'])
                && parts(row).iter().any(|part| {
                    count_of(part).is_some_and(|rest| matches!(rest, "shell" | "shells"))
                })
        }) {
            return Self::Background;
        }
        let mut modes = 0;
        for (at, row) in below.iter().enumerate() {
            if at == 0 && claude_status(row) {
                continue;
            }
            let parts = parts(row);
            let measured = parts.split_first().is_some_and(|(mode, hints)| {
                CLAUDE_MODES.contains(&mode.as_str())
                    && hints.iter().all(|hint| HINTS.contains(&hint.as_str()))
            });
            if !measured {
                return Self::Unknown((*row).to_owned());
            }
            modes += 1;
        }
        if modes == 1 {
            Self::Measured
        } else {
            Self::Unknown(format!("{modes} mode rows"))
        }
    }

    /// Codex draws its status line, wrapped on a narrow pane, and one row of
    /// hints.
    fn codex(screen: &str) -> Self {
        let Some(prompt) = harness_state::codex_prompt_line(screen) else {
            return Self::NoBox;
        };
        let rows: Vec<String> = screen
            .lines()
            .map(|row| row.trim_end().to_owned())
            .collect();
        let lower = harness_state::ruled_end(&rows, prompt).unwrap_or(prompt);
        let below: Vec<&str> = rows[lower + 1..]
            .iter()
            .map(|row| row.trim())
            .filter(|row| !row.is_empty())
            .collect();
        let Some((hints, status)) = below.split_last() else {
            return Self::Unknown("no footer".to_owned());
        };
        let whole = |row: &str| {
            row.split("  ")
                .flat_map(|cell| cell.split(" · "))
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .all(|part| HINTS.contains(&part) || codex_warnings(part))
        };
        if !hints.starts_with(['←', '?']) || !whole(hints) {
            return Self::Unknown((*hints).to_owned());
        }
        if codex_status(status) {
            Self::Measured
        } else {
            Self::Unknown(status.join(" "))
        }
    }
}

/// Whether `text` is `head`, a whole percentage and `tail`.
fn percent(text: &str, head: &str, tail: &str) -> bool {
    text.strip_prefix(head)
        .and_then(|rest| rest.strip_suffix(tail))
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()))
}

/// A cell of the owner's status line that may follow the directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusCell {
    Branch,
    /// A whole percentage behind these words.
    Percent(&'static str),
    Cost,
    Cache,
}

/// The cells after the directory in their order. The owner's script leaves out
/// what it does not know.
const STATUS_CELLS: [StatusCell; 6] = [
    StatusCell::Branch,
    StatusCell::Percent("ctx "),
    StatusCell::Cost,
    StatusCell::Cache,
    StatusCell::Percent("5h "),
    StatusCell::Percent("7d "),
];

/// What the cache cell says.
const CACHE_WORDS: [&str; 2] = ["cache warm", "cache cold"];

impl StatusCell {
    /// Whether `cell` is this cell, whole.
    fn is(self, cell: &str) -> bool {
        match self {
            Self::Branch => marked(cell, "🌿 "),
            Self::Percent(head) => percent(cell, head, "%"),
            Self::Cost => cell.strip_prefix('$').is_some_and(|sum| {
                sum.starts_with(|first: char| first.is_ascii_digit())
                    && sum
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'.')
            }),
            Self::Cache => CACHE_WORDS.contains(&cell),
        }
    }

    /// Whether a cut can have left `text` of this cell. A whole percentage is
    /// not: it was cut only when another cell follows.
    fn begins(self, text: &str) -> bool {
        match self {
            Self::Branch => "🌿 ".starts_with(text),
            Self::Percent(head) => head.starts_with(text) || percent(text, head, ""),
            Self::Cost => "$".starts_with(text),
            Self::Cache => CACHE_WORDS.iter().any(|word| word.starts_with(text)),
        }
    }
}

/// Whether `cell` is `mark` and a free word.
fn marked(cell: &str, mark: &str) -> bool {
    cell.strip_prefix(mark)
        .is_some_and(|word| !word.trim().is_empty())
}

/// Whether `row` is the status line the owner's script draws for Claude: its
/// cells in their order, all but the first two optional. Only the model, the
/// directory and the branch are free words.
///
/// Claude cuts a row that is wider than the pane and ends it in `…` (measured
/// 2026-12-24 at 80 columns). Such a row counts when what the cut left of its
/// last cell begins one that may stand there. The directory has to be whole,
/// which only the two spaces after it prove.
fn claude_status(row: &str) -> bool {
    let (whole, rest) = match row.strip_suffix('…') {
        None => (row, None),
        Some(shown) => match shown.rsplit_once("  ") {
            Some((whole, rest)) => (whole, Some(rest)),
            None => return false,
        },
    };
    let mut cells = whole
        .split("  ")
        .map(str::trim)
        .filter(|cell| !cell.is_empty());
    let opened = cells.next().is_some_and(|cell| marked(cell, "🧠 "))
        && cells.next().is_some_and(|cell| marked(cell, "📁 "));
    if !opened || row.matches('…').count() != usize::from(rest.is_some()) {
        return false;
    }
    let mut later = &STATUS_CELLS[..];
    for cell in cells {
        let Some(at) = later.iter().position(|next| next.is(cell)) else {
            return false;
        };
        later = &later[at + 1..];
    }
    rest.is_none_or(|rest| {
        // A cell that the cut left whole was cut in the gap to another one.
        let gap = rest.strip_suffix(' ').unwrap_or(rest);
        later.iter().any(|next| next.begins(rest))
            || later
                .split_last()
                .is_some_and(|(_, inner)| inner.iter().any(|next| next.is(gap)))
    })
}

/// Whether `rows` are Codex's status line: the model, the directory, at most
/// one branch and its two measured counts. A narrow pane wraps it beside a `·`,
/// at a space of a count, after a `/` or a `-` of the directory (measured
/// 2026-12-22, 0.179.0, and 2026-12-23, 0.179.0 and 0.180.0) and after a `-` of
/// the branch (measured 2026-12-24). A wrap after a `-` of the model or a `/` of
/// the branch is assumed, not measured. A row that joins anywhere else is
/// another one: no count holds either sign, so none is left there.
fn codex_status(rows: &[&str]) -> bool {
    let context = |part: &str| percent(part, "Context ", "% used");
    let weekly = |part: &str| percent(part, "weekly ", "% left");
    let in_count = |line: &str, row: &str| {
        let head = line.rsplit('·').next().unwrap_or_default().trim();
        let tail = row.split('·').next().unwrap_or_default().trim();
        let joined = format!("{head} {tail}");
        context(&joined) || weekly(&joined)
    };
    let mut line = String::new();
    for row in rows {
        let joins = line.is_empty() || line.ends_with(['/', '-']);
        if line.ends_with('·') || !line.is_empty() && row.starts_with('·') || in_count(&line, row)
        {
            line.push(' ');
        } else if !joins {
            return false;
        }
        line.push_str(row);
    }
    let word = |part: &str| !part.is_empty() && !part.contains(char::is_whitespace);
    let mut parts = line.split(" · ").skip(1).peekable();
    let placed = parts
        .next()
        .is_some_and(|dir| dir.starts_with(['~', '/']) && word(dir));
    let _ = parts.next_if(|part| word(part));
    let _ = parts.next_if(|part| context(part));
    let _ = parts.next_if(|part| weekly(part));
    harness_state::codex_footer(&line) && placed && parts.next().is_none() && !line.contains('…')
}

/// Codex's count of start warnings: `⚠ 2 warnings`, or `⚠ 2` on a narrow pane.
fn codex_warnings(part: &str) -> bool {
    part.strip_prefix("⚠ ").is_some_and(|rest| {
        rest.bytes().all(|byte| byte.is_ascii_digit()) && !rest.is_empty()
            || count_of(rest).is_some_and(|noun| matches!(noun, "warning" | "warnings"))
    })
}

// ---- the vendor's record of a compaction -----------------------------------

/// How much of the store before the dispatch must stay as it was.
const ANCHOR: u64 = 64 * 1024;
/// The most bytes a compaction may append before ae stops looking for its row.
const APPENDED: u64 = 64 * 1024 * 1024;
/// The longest first row of a Codex rollout ae reads.
const HEAD: u64 = 1024 * 1024;

/// The conversation file as it was before the compaction was dispatched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Baseline {
    path: PathBuf,
    node: (u64, u64),
    offset: u64,
    anchor: Vec<u8>,
}

impl Baseline {
    /// Read the file at `path` that holds conversation `id` of `tool`.
    ///
    /// # Errors
    ///
    /// Why a later row in it could not be told from an earlier one.
    pub(crate) fn read(tool: ToolKind, id: &str, path: &Path) -> Result<Self, String> {
        let (file, node, offset) = opened(path)?;
        names(tool, id, &file, offset)?;
        Ok(Self {
            path: path.to_owned(),
            node,
            offset,
            anchor: anchor(&file, offset)?,
        })
    }

    /// The same file as it is now, read through one handle: it only grew since
    /// this baseline.
    ///
    /// # Errors
    ///
    /// Why it is another file, or a later row in it could not be told from an
    /// earlier one.
    pub(crate) fn advanced(&self, tool: ToolKind, id: &str, path: &Path) -> Result<Self, String> {
        let (file, offset) = self.grown(tool, id, path)?;
        Ok(Self {
            path: self.path.clone(),
            node: self.node,
            offset,
            anchor: anchor(&file, offset)?,
        })
    }

    /// Whether [`Self::compacted`] still reads as far as `now`.
    pub(crate) fn reads_to(&self, now: &Self) -> bool {
        now.offset.saturating_sub(self.offset) <= APPENDED
    }

    /// Whether the file, which must now be found at `path`, got a row since
    /// that proves a compaction of conversation `id`.
    ///
    /// # Errors
    ///
    /// Why the file is not the one this baseline describes.
    pub(crate) fn compacted(&self, tool: ToolKind, id: &str, path: &Path) -> Result<bool, String> {
        let (file, len) = self.grown(tool, id, path)?;
        if len - self.offset > APPENDED {
            return Err("the conversation file grew past what ae reads".to_owned());
        }
        Ok(proves_compaction(
            tool,
            id,
            &range(&file, self.offset, len)?,
        ))
    }

    /// The file and its length, when it is this baseline's own and only grew.
    ///
    /// # Errors
    ///
    /// Why it is not.
    fn grown(&self, tool: ToolKind, id: &str, path: &Path) -> Result<(File, u64), String> {
        if path != self.path {
            return Err("the conversation file moved".to_owned());
        }
        let (file, node, len) = opened(path)?;
        if node != self.node || len < self.offset {
            return Err("the conversation file was replaced or cut".to_owned());
        }
        if range(&file, self.offset.saturating_sub(ANCHOR), self.offset)? != self.anchor {
            return Err("the conversation file was rewritten".to_owned());
        }
        names(tool, id, &file, len)?;
        Ok((file, len))
    }
}

/// Open the regular file at `path`: its handle, its identity and its length.
fn opened(path: &Path) -> Result<(File, (u64, u64), u64), String> {
    let told = |why: io::Error| format!("the conversation file cannot be read: {why}");
    let file = crate::store::open_regular(path).map_err(told)?;
    let meta = file.metadata().map_err(told)?;
    Ok((file, (meta.dev(), meta.ino()), meta.len()))
}

/// The last bytes of the first `offset` bytes of `file`, which end a row.
fn anchor(file: &File, offset: u64) -> Result<Vec<u8>, String> {
    let bytes = range(file, offset.saturating_sub(ANCHOR), offset)?;
    if bytes.last() == Some(&b'\n') {
        Ok(bytes)
    } else {
        Err("the conversation file does not end with a whole row".to_owned())
    }
}

/// The bytes `from..to` of `file`, whole or not at all.
fn range(file: &File, from: u64, to: u64) -> Result<Vec<u8>, String> {
    let len = usize::try_from(to.saturating_sub(from)).map_err(|why| why.to_string())?;
    let mut bytes = vec![0; len];
    file.read_exact_at(&mut bytes, from)
        .map_err(|why| format!("the conversation file cannot be read: {why}"))?;
    Ok(bytes)
}

/// Whether a Codex rollout of `len` bytes is conversation `id`: its rows do not
/// name the conversation again, so its first one must. A Claude row names it.
fn names(tool: ToolKind, id: &str, file: &File, len: u64) -> Result<(), String> {
    if tool.refresh_reads() != RefreshReads::StatusLine {
        return Ok(());
    }
    let head = range(file, 0, len.min(HEAD))?;
    let first = head.split(|byte| *byte == b'\n').next().unwrap_or_default();
    if first.len() < head.len() && opens_codex(id, first) {
        Ok(())
    } else {
        Err("the first row of the rollout does not name this conversation".to_owned())
    }
}

/// Whether `row` is the `session_meta` row of conversation `id`.
fn opens_codex(id: &str, row: &[u8]) -> bool {
    parsed(row).is_some_and(|row| {
        only_str(&row, "type") == Some("session_meta")
            && only(&row, "payload").and_then(|meta| only_str(meta, "id")) == Some(id)
    })
}

/// Whether the rows `appended` to the store of conversation `id` hold the one
/// row `tool` writes when it has compacted: whole, at the top level, and with
/// each of its keys once. The words in a message prove nothing.
#[must_use]
pub fn proves_compaction(tool: ToolKind, id: &str, appended: &[u8]) -> bool {
    let Some(end) = appended.iter().rposition(|byte| *byte == b'\n') else {
        return false;
    };
    appended[..end]
        .split(|byte| *byte == b'\n')
        .filter_map(parsed)
        .any(|row| match tool.refresh_reads() {
            RefreshReads::ModeRow => {
                only_str(&row, "type") == Some("system")
                    && only_str(&row, "subtype") == Some("compact_boundary")
                    && only_str(&row, "sessionId") == Some(id)
            }
            RefreshReads::StatusLine => only_str(&row, "type") == Some("compacted"),
            RefreshReads::None => false,
        })
}

pub(crate) fn parsed(row: &[u8]) -> Option<Value> {
    crate::json::parse_verbatim(std::str::from_utf8(row).ok()?).ok()
}

/// The value of `key`, when `row` is an object that has it exactly once.
pub(crate) fn only<'a>(row: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Obj(members) = row else {
        return None;
    };
    let mut found = members.iter().filter(|(name, _)| name == key);
    match (found.next(), found.next()) {
        (Some((_, value)), None) => Some(value),
        _ => None,
    }
}

pub(crate) fn only_str<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    only(row, key).and_then(Value::as_str)
}

#[cfg(test)]
mod tests;
