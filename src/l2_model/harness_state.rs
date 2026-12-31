//! Pure classification of the current harness frame already captured by the watchdog.
//!
//! Shared residual, accepted for all four bottom-anchored identity grammars
//! together: a QUOTED frame that ends exactly at the tool's live geometry —
//! the same bottom rows in the same order — while the tool's own composer is
//! absent reads as observed, because a plain capture carries no provenance.
//! The obligation is on the wiring slice: an identity read from a capture
//! whose tool-composed signal is false must not be trusted.
//!
//! Claude Code 2.1.358 (fixtures `claude-copy-session/`): after it copied a
//! conversation to another login it leaves one notice over the empty box,
//! `∷ Copied to <login>. The original stays with <login>.`; only that whole
//! notice reads as rest, like the idle compaction of 2.1.353.

use std::borrow::Cow;

use crate::event_text::terminal_cells;
use crate::sgr::{Fg, Segment};
use crate::tool::{IdentitySpec, InputModel, PersistentFooter, RefreshReads, ToolKind};
use crate::watchdog;

mod sidesplit;

/// The runs belonging to the live input area, with its own width where
/// Codex shares a pane. Keep the original style and row numbers: clipping
/// the raw escape stream would also discard the next row's SGR state.
pub(crate) fn composer_segments(capture: &str, model: InputModel) -> (Vec<Segment>, Option<usize>) {
    let mut segments = crate::sgr::parse(capture);
    let columns = if model == InputModel::StyleDelimited {
        sidesplit::project(capture, &mut segments)
    } else {
        None
    };
    (segments, columns)
}

/// The same area for readers of printed rows, including plain scrollback.
pub(crate) fn main_thread(capture: &str) -> Cow<'_, str> {
    if !capture.contains('│') {
        return Cow::Borrowed(capture);
    }
    let (segments, columns) = composer_segments(capture, InputModel::StyleDelimited);
    if columns.is_some() || segments.is_empty() {
        Cow::Owned(crate::sgr::plain_rows(&segments))
    } else {
        Cow::Borrowed(capture)
    }
}

/// What the current, positively recognized harness frame says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HarnessState {
    /// The harness is executing a turn.
    Busy,
    /// Codex is waiting for the service to continue its current turn.
    CodexServiceWait,
    /// The harness is waiting at its empty input box.
    Idle,
    /// The frame is unsupported, incomplete, transitional, or otherwise ambiguous.
    #[default]
    Unknown,
}

/// Independently observed identity fields from the current harness frame.
///
/// A missing field is deliberately different from a guessed value: the frame
/// may prove effort while its model label is unfamiliar (or vice versa).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HarnessIdentity {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl HarnessState {
    /// The stable low-cardinality spelling of the execution state.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Busy | Self::CodexServiceWait => "busy",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }

    /// Both ordinary work and a Codex service wait keep the turn in progress.
    pub(crate) const fn is_busy(self) -> bool {
        matches!(self, Self::Busy | Self::CodexServiceWait)
    }

    /// The observed pane option also carries the source of a named Busy state.
    pub(crate) const fn option_word(self) -> &'static str {
        match self {
            Self::CodexServiceWait => CODEX_SERVICE_WAIT_OPTION,
            _ => self.as_str(),
        }
    }

    /// The words the human `ae list` table prints for what the frame shows.
    ///
    /// An empty input box is a fact about the harness, not about the task: a
    /// seat that declared `working` shows one too. So it reads `input ready`,
    /// and [`Self::as_str`] stays the protocol spelling every machine reads.
    #[must_use]
    pub const fn human(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::CodexServiceWait => "busy (codex service wait)",
            Self::Idle => "input ready",
            Self::Unknown => "unknown",
        }
    }
}

const CODEX_SERVICE_WAIT_OPTION: &str = "codex-service-wait";

pub(crate) const CODEX_SERVICE_WAIT_REASON: &str = "codex service wait";

/// The idle episode carried in the watchdog-owned observed pane option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleCarry {
    /// First positive idle observation, as epoch seconds.
    pub since_epoch: i64,
    /// Successful reminder deliveries in this episode.
    pub nudges: u32,
    /// Consecutive reminder attempts that could not be delivered.
    pub undelivered: u32,
    /// Stable slot+agent identity hash guarding pane-id reuse.
    pub identity: u64,
    /// Stable fingerprint of the newest declaration already applied.
    pub declaration: Option<u64>,
}

/// Read the public state from a watchdog-owned pane option.
///
/// Malformed carry is `Unknown`, never an assertion that the harness is idle.
#[must_use]
pub fn observed_from_option(value: &str) -> HarnessState {
    match value {
        "busy" => HarnessState::Busy,
        CODEX_SERVICE_WAIT_OPTION => HarnessState::CodexServiceWait,
        "unknown" => HarnessState::Unknown,
        "idle" => HarnessState::Idle,
        value => decode_carry(value).map_or(HarnessState::Unknown, |(frame, _)| frame),
    }
}

/// Encode one idle episode without adding another tmux observation door.
#[must_use]
pub fn encode_idle(carry: IdleCarry) -> String {
    encode_carry(HarnessState::Idle, carry)
}

/// Encode an idle episode while retaining the current public frame.
#[must_use]
pub(crate) fn encode_carry(frame: HarnessState, carry: IdleCarry) -> String {
    let frame = match frame {
        HarnessState::Idle => "idle",
        HarnessState::Unknown => "unknown",
        HarnessState::Busy | HarnessState::CodexServiceWait => {
            return frame.option_word().to_owned();
        }
    };
    format!(
        "{frame}:{}:{}:{}:{}:{}",
        carry.since_epoch,
        carry.nudges,
        carry.undelivered,
        carry.identity,
        carry
            .declaration
            .map_or_else(|| "-".to_owned(), |value| value.to_string()),
    )
}

/// The watchdog's witness that a codex Busy frame decayed to Unknown: the
/// pane, the live tool start, the digest of the capture that decayed and the
/// epoch of that capture. Published in a pane option anyone on the tmux server
/// can set, so a reader treats it as a claim, never as authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenWitness {
    /// The pane id, `%<digits>`.
    pub pane: String,
    /// The tool start, `<slot>:<launch>:<pid>` as `autotrust::start_of` spells it.
    pub start: String,
    /// `watchdog::capture_digest` of the decayed capture.
    pub digest: u64,
    /// Epoch seconds of that capture.
    pub observed: i64,
}

/// The version word that leads a witness.
const FROZEN_WORD: &str = "frozen1";

/// The longest witness a reader accepts, in bytes.
const FROZEN_MAX_BYTES: usize = 256;

/// Encode a witness, or `None` when a field falls outside the grammar
/// [`decode_frozen`] accepts: the publisher then writes no witness at all.
#[must_use]
pub fn encode_frozen(witness: &FrozenWitness) -> Option<String> {
    let text = format!(
        "{FROZEN_WORD} {} {} {:016x} {}",
        witness.pane, witness.start, witness.digest, witness.observed
    );
    (decode_frozen(&text).as_ref() == Some(witness)).then_some(text)
}

/// Decode a witness by its exact grammar, at most 256 bytes:
/// `frozen1 <pane> <start> <digest> <observed>`, single spaces, no trailing
/// byte. `pane` is `%` and 1–9 digits, `start` is `<slot>:<launch>:<pid>`
/// (slot 1–64 and launch 1–128 of `[A-Za-z0-9._-]`, pid a nonzero u32),
/// `digest` exactly 16 lowercase hex digits, `observed` 1–12 digits. Every
/// number is canonical decimal. Anything else is no witness.
///
/// ```
/// use ae::harness_state::{decode_frozen, encode_frozen};
/// let raw = "frozen1 %7 main:abc-1:4242 00000000000000ff 1700000000";
/// let witness = decode_frozen(raw).expect("valid witness");
/// assert_eq!(witness.digest, 255);
/// assert_eq!(encode_frozen(&witness).as_deref(), Some(raw));
/// assert_eq!(decode_frozen("frozen1 %7 main:abc-1:4242 00000000000000FF 1700000000"), None);
/// assert_eq!(decode_frozen(&format!("{raw} ")), None);
/// ```
#[must_use]
pub fn decode_frozen(value: &str) -> Option<FrozenWitness> {
    if value.len() > FROZEN_MAX_BYTES || !value.is_ascii() {
        return None;
    }
    let mut fields = value.split(' ');
    if fields.next()? != FROZEN_WORD {
        return None;
    }
    let (pane, start, digest, observed) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    if fields.next().is_some() {
        return None;
    }
    let pane_digits = pane.strip_prefix('%')?;
    if !(1..=9).contains(&pane_digits.len()) || canonical_decimal(pane_digits).is_none() {
        return None;
    }
    let mut parts = start.split(':');
    let (slot, launch, pid) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || !start_token(slot, 64)
        || !start_token(launch, 128)
        || canonical_decimal(pid)
            .and_then(|pid| u32::try_from(pid).ok())
            .is_none_or(|pid| pid == 0)
    {
        return None;
    }
    if digest.len() != 16
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    let digest = u64::from_str_radix(digest, 16).ok()?;
    if observed.len() > 12 {
        return None;
    }
    let observed = i64::try_from(canonical_decimal(observed)?).ok()?;
    Some(FrozenWitness {
        pane: pane.to_owned(),
        start: start.to_owned(),
        digest,
        observed,
    })
}

/// A run of ASCII digits with no leading zero (bare `0` allowed), as a number.
fn canonical_decimal(text: &str) -> Option<u64> {
    let canonical = !text.is_empty()
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if !canonical {
        return None;
    }
    text.parse().ok()
}

/// One slot or launch token of a witness start: 1..=`max` bytes of
/// `[A-Za-z0-9._-]`.
fn start_token(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Recover a well-formed idle episode after a watchdog restart.
#[must_use]
pub fn decode_idle(value: &str) -> Option<IdleCarry> {
    decode_carry(value).map(|(_, carry)| carry)
}

fn decode_carry(value: &str) -> Option<(HarnessState, IdleCarry)> {
    let mut fields = value.split(':');
    let frame = match fields.next()? {
        "idle" => HarnessState::Idle,
        "unknown" => HarnessState::Unknown,
        _ => return None,
    };
    let carry = IdleCarry {
        since_epoch: fields.next()?.parse().ok()?,
        nudges: fields.next()?.parse().ok()?,
        undelivered: fields.next()?.parse().ok()?,
        identity: fields.next()?.parse().ok()?,
        declaration: match fields.next() {
            None | Some("-") => None,
            Some(value) => Some(value.parse().ok()?),
        },
    };
    (fields.next().is_none() && carry.since_epoch >= 0).then_some((frame, carry))
}

/// A positively recognized frame: its verdict, and the row the verdict was
/// judged by — claude's nearest non-chrome row above the box, codex's row
/// above the composer — `None` when the frame has no such row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameReading {
    pub state: HarnessState,
    pub current: Option<String>,
}

/// Classify only a positively recognized current harness frame.
#[must_use]
pub fn classify(capture: &str, tool: ToolKind) -> HarnessState {
    read_frame(capture, tool).map_or(HarnessState::Unknown, |frame| frame.state)
}

/// A notice in the transcript can outlive the limit. Require the current
/// Codex row or the tool's own proof that the limit still stands.
pub(crate) fn standing_limit(capture: &str, agent_bin: &str) -> bool {
    let tool = ToolKind::from_binary_name(agent_bin);
    if tool.refresh_reads() == RefreshReads::StatusLine {
        // The live terminal status sits between the latest turn and the box.
        // Omit just that row when asking which turn is current.
        let main = main_thread(capture);
        let capture = main.as_ref();
        let mut rows = codex_rows(capture);
        let without_status = codex_prompt(&rows).and_then(|prompt| {
            let cell = codex_terminals(&rows[..prompt])?;
            let at = rows
                .get(..prompt)?
                .iter()
                .rposition(|row| row.trim_start().starts_with(&cell))?;
            rows.remove(at);
            Some(rows.join("\n"))
        });
        let frame = without_status.as_deref().unwrap_or(capture);
        let Some(current) = read_frame(frame, tool).and_then(|frame| frame.current) else {
            return false;
        };
        return watchdog::limit_rows(capture, agent_bin).is_some_and(|rows| {
            rows.iter()
                .any(|row| row.trim().replace('\u{a0}', " ") == current)
        });
    }
    watchdog::limit_menu_idle(capture, agent_bin)
        || watchdog::limit_footer_idle(capture, agent_bin)
        || watchdog::limit_standing(capture, agent_bin) == watchdog::LimitStanding::Stands
}

/// The first input row and the closing rule of Claude's drawn box. A wrapped
/// draft can quote a rule and a mode row. Only the rows below the last rule
/// belong to the footer.
fn claude_box(rows: &[&str]) -> Option<(usize, usize)> {
    claude_box_with_marker(rows, '❯')
}

fn claude_box_with_marker(rows: &[&str], marker: char) -> Option<(usize, usize)> {
    let lower = rows
        .iter()
        .rposition(|row| claude_box_bottom(row.trim_end()))?;
    let upper = rows[..lower].iter().rposition(|row| {
        claude_border(row.trim_end()) || claude_scroll_border(row.trim_end(), '↑')
    })?;
    (rows[upper + 1].starts_with(marker) || claude_scroll_border(rows[upper].trim_end(), '↑'))
        .then_some((upper + 1, lower))
}

/// A queued message or draft can hide the empty prompt that the ordinary
/// frame reader needs. Only the tool's own rows outside the box count.
pub(crate) fn running_turn(capture: &str, agent_bin: &str) -> bool {
    let tool = ToolKind::from_binary_name(agent_bin);
    classify(capture, tool).is_busy() || turn_with_input(capture, tool)
}

/// A stop warns about unsent text. Claude can still show a spinner while
/// the person types. Only the interrupt offer suggests the text is queued.
pub(crate) fn may_be_queued(capture: &str, tool: ToolKind) -> bool {
    if tool.refresh_reads() != RefreshReads::ModeRow {
        return turn_with_input(capture, tool);
    }
    let rows = claude_stock_rows(capture);
    claude_box(&rows).is_some_and(|(_, lower)| claude_offer(&rows[lower + 1..]))
}

/// Extra evidence for a stop when the frame alone did not prove work.
/// The ordinary frame and its idle clock keep their empty-box rules.
pub(crate) fn turn_with_input(capture: &str, tool: ToolKind) -> bool {
    match tool.refresh_reads() {
        RefreshReads::ModeRow => {
            let rows = claude_stock_rows(capture);
            let Some((prompt, lower)) =
                claude_box(&rows).or_else(|| claude_box_with_marker(&rows, '!'))
            else {
                return false;
            };
            claude_offer(&rows[lower + 1..]) || claude_live(claude_output(&rows[..prompt - 1]))
        }
        RefreshReads::StatusLine => {
            let main = main_thread(capture);
            let capture = main.as_ref();
            let Some(prompt) = codex_prompt_line(capture) else {
                return false;
            };
            let rows: Vec<_> = capture.lines().map(str::to_owned).collect();
            let Some(input) = rows.get(prompt) else {
                return false;
            };
            let lower = ruled_end(&rows, prompt);
            // A matched pair of rules puts the upper one just before the prompt.
            let top = prompt - usize::from(lower.is_some());
            // Read past queued previews and status details as for an empty
            // box. A clipped Working row directly over the box also counts.
            let over = &rows[..top];
            let working = codex_ruled_turn(over, None).is_some_and(|frame| frame.state.is_busy())
                || over
                    .iter()
                    .rfind(|row| !row.trim().is_empty())
                    .is_some_and(|row| row.starts_with("• Working ("));
            if !working {
                return false;
            }
            if has_human_draft(capture, tool) {
                return true;
            }
            // The model footer can be clipped at the lower rule or replaced
            // by a queue hint on older Codex. A dialog choice alone is no box.
            input.trim() != "›"
                && match lower {
                    Some(end) => rows[end + 1..].iter().all(|row| row.trim().is_empty()),
                    None => rows[prompt + 1..]
                        .iter()
                        .rfind(|row| !row.trim().is_empty())
                        .is_some_and(|row| row.trim_start().starts_with("tab to queue message")),
                }
        }
        RefreshReads::None => false,
    }
}

/// At 40 columns the mode row can offer only the start of the interrupt label.
fn claude_offer(footer: &[&str]) -> bool {
    let mode = footer.iter().rev().map(|row| row.trim()).find(|row| {
        claude_mode(row)
            || row.starts_with("-- VISUAL -- ")
            || row.starts_with("-- VISUAL LINE -- ")
    });
    mode.is_some_and(interrupt_offered)
        || footer
            .iter()
            .any(|row| row.trim_start().starts_with(['⏵', '⏸']) && row.contains("esc to interrupt"))
}

/// Whether any footer row names the interrupt, a person's own status row too.
/// It only withholds a proof of rest and never proves a turn.
fn claude_offer_named(footer: &[&str]) -> bool {
    claude_offer(footer) || footer.iter().any(|row| row.contains("esc to interrupt"))
}

/// Check the box geometry after the styled capture proved it occupied.
/// A selected menu option can look occupied, even directly under a rule.
pub(crate) fn draft_box(plain: &str, tool: ToolKind) -> bool {
    match tool.refresh_reads() {
        RefreshReads::ModeRow => {
            let rows = claude_rows(plain);
            claude_box(&rows).is_some_and(|(prompt, lower)| {
                !watchdog::numbered(rows[prompt], '❯')
                    && !rows[lower + 1..]
                        .iter()
                        .any(|row| row.trim_start().starts_with('❯'))
            })
        }
        RefreshReads::StatusLine => {
            let main = main_thread(plain);
            let plain = main.as_ref();
            let Some(prompt) = codex_prompt_line(plain) else {
                return false;
            };
            let rows: Vec<_> = plain.lines().map(str::to_owned).collect();
            let Some([input, below @ ..]) = rows.get(prompt..) else {
                return false;
            };
            if watchdog::numbered(input, '›') {
                return false;
            }
            ruled_end(&rows, prompt).is_some()
                || below.iter().rfind(|row| codex_ink(row)).is_some_and(|row| {
                    codex_footer(row.trim()) || row.trim_start().starts_with("tab to queue message")
                })
        }
        RefreshReads::None => false,
    }
}

/// The marker the tool itself draws while background work of the seat runs, as
/// a refusal names it: Claude's `1 shell` or `2 background tasks`, Codex's
/// `1 background terminal running`. Ending the tool ends that work, so a proof
/// before a stop asks here. [`classify`] does not: an idle seat with a shell
/// still takes messages.
///
/// Claude's mode row sits under the box with the agent block below it.
/// Codex draws a terminal count above the box and a side chat shortcut
/// below it. The same words elsewhere can be transcript or draft.
#[must_use]
pub(crate) fn background_work(capture: &str, tool: ToolKind) -> Option<String> {
    match tool.refresh_reads() {
        RefreshReads::ModeRow => claude_work(capture),
        RefreshReads::StatusLine => codex_work(capture),
        RefreshReads::None => None,
    }
}

/// What Claude draws under its box for running background work: the cell of its
/// mode row that counts it, as drawn, or else the block that lists its agents.
/// A lone agent has no count, and with the block selected the mode row is gone.
fn claude_work(capture: &str) -> Option<String> {
    let (rule, under) = claude_below(capture)?;
    let mode = under.iter().rposition(|row| claude_mode(row.trim_start()));
    // At 20 to 24 columns only ⏵⏵ bypass survives before the count.
    // Without a known mode, trust the arrows only on the last row.
    let row = mode.map(|at| under[at]).or_else(|| {
        under
            .last()
            .copied()
            .filter(|row| row.trim_start().starts_with(['⏵', '⏸']))
    });
    let agents = &under[mode.map_or(0, |at| at + 1)..];
    row.and_then(claude_count_cell)
        .or_else(|| claude_agents(agents).then_some("background agent"))
        .or_else(|| {
            row.is_some_and(|row| claude_count_cut(row) || hidden_count(row, rule))
                .then_some("background count cut")
        })
        .map(str::to_owned)
}

/// At 40 to 42 columns even the separator of a live shell can disappear.
/// Keep the indent in the width. This holds a stop but proves no work for
/// the overview.
fn hidden_count(row: &str, rule: &str) -> bool {
    match row.trim_start().strip_prefix(CLAUDE_INSERT) {
        Some(CUT_BYPASS) => true,
        Some(BYPASS) => terminal_cells(row) + 4 > terminal_cells(rule),
        _ => false,
    }
}

/// Whether `under` holds the block Claude draws while an agent runs: a row for
/// `main` and one per agent. The marks swap when the owner opens an agent's
/// view, and the type of an agent is free text, so neither tells an agent. An
/// ended agent leaves the block, at the latest when the owner returns to `main`.
fn claude_agents(under: &[&str]) -> bool {
    let names: Vec<&str> = under
        .iter()
        .map(|row| row.trim_start())
        .map(|row| row.strip_prefix('❯').map_or(row, str::trim_start))
        .filter_map(|row| row.strip_prefix("⏺ ").or_else(|| row.strip_prefix("◯ ")))
        .collect();
    names.len() > 1
        && names
            .iter()
            .any(|name| name.split_whitespace().next() == Some("main"))
}

/// The cell after the mode that starts with a count, whatever it counts: no
/// known hint starts with one, and an unknown word is work rather than a hint.
/// In a narrow pane Claude cuts the last cell.
fn claude_count_cell(row: &str) -> Option<&str> {
    let (_, cells) = row.strip_suffix(" ·").unwrap_or(row).split_once(" · ")?;
    cells
        .split(" · ")
        // Claude can draw a hint at the right edge, a gap after the last cell.
        .map(|cell| cell.split_once("  ").map_or(cell, |(head, _)| head))
        .find(|cell| {
            let rest = cell.trim_start_matches(|ch: char| ch.is_ascii_digit());
            rest != *cell && (rest.is_empty() || rest.starts_with(' '))
        })
}

/// Whether a narrow pane left just the separator after the mode, before even
/// the first digit fits. After the key hint, it introduces another hint.
fn claude_count_cut(row: &str) -> bool {
    row.strip_suffix(" ·")
        .is_some_and(|mode| !mode.contains(" · ") && !mode.ends_with(" (shift+tab to cycle)"))
}

/// The last row that starts with Claude's prompt sign.
fn claude_prompt(rows: &[&str]) -> Option<usize> {
    rows.iter().rposition(|row| row.starts_with('❯'))
}

/// The closing rule and the non-blank rows below it with their indents.
/// A status line or an agent selection can start with ❯. An indented
/// rule can belong to a draft.
pub(crate) fn claude_below(capture: &str) -> Option<(&str, Vec<&str>)> {
    let rows = claude_rows(capture);
    let lower = rows.iter().rposition(|row| claude_border(drawn(row)))?;
    claude_prompt(&rows[..lower])?;
    let under = rows[lower + 1..]
        .iter()
        .map(|row| drawn(row))
        .filter(|row| !row.is_empty())
        .collect();
    Some((drawn(rows[lower]), under))
}

/// The shortcut for an open side chat lives below the ruled box.
/// A warning may share its row, after a run of blanks.
fn codex_work(capture: &str) -> Option<String> {
    let main = main_thread(capture);
    let rows = codex_rows(&main);
    let prompt = codex_prompt(&rows)?;
    if let Some(lower) = ruled_end(&rows, prompt)
        && rows[lower + 1..]
            .iter()
            .flat_map(|row| row.split(" · "))
            .any(|cell| {
                cell.trim_start()
                    .strip_prefix("⌃/ for side")
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
            })
    {
        return Some("an open side chat".to_owned());
    }
    codex_terminals(&rows[..prompt])
}

/// Codex counts terminals immediately above its input box, blank rows
/// aside. A narrow pane clips the tail, so only the head decides.
fn codex_terminals(rows: &[String]) -> Option<String> {
    let row = rows
        .iter()
        .rev()
        .map(|row| row.trim())
        .find(|row| !row.is_empty() && !claude_border(row))?;
    count_of(row)
        .is_some_and(|rest| rest.starts_with("background terminal"))
        .then(|| row.split(" · ").next().unwrap_or(row).to_owned())
}

/// What follows the leading count of `text`, when it starts with one.
pub(crate) fn count_of(text: &str) -> Option<&str> {
    let (count, rest) = text.split_once(' ')?;
    (!count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())).then_some(rest)
}

#[cfg(test)]
mod codexready_spec;
#[cfg(test)]
mod codexstart_spec;
#[cfg(test)]
mod draftturn_spec;
#[cfg(test)]
mod errsign_spec;
#[cfg(test)]
mod shellmark_spec;
#[cfg(test)]
mod stockclaude_spec;

/// The frame [`classify`] judges, or `None` when its grammar recognizes none.
#[must_use]
pub fn read_frame(capture: &str, tool: ToolKind) -> Option<FrameReading> {
    match tool.input_model() {
        // A dictation runs in the composer, so a frame that shows one is no
        // idle frame, whatever the row above the box says. The positive voice
        // read comes first: a voice row the frame grammar rejects still reads
        // as the dictation it shows.
        InputModel::BorderDelimited => {
            if !observable(tool) {
                return read_muse(capture);
            }
            let frame = read_claude(capture);
            if !dictation(capture, tool).active() {
                return frame;
            }
            Some(FrameReading {
                state: HarnessState::Busy,
                current: frame.and_then(|frame| frame.current),
            })
        }
        InputModel::StyleDelimited => read_codex(capture),
        InputModel::Unmodelled => None,
    }
}

/// What the seat's own tool start proves of its harness release, for the one
/// reading a release gates: codex 0.174.0's blank-row composer at rest.
///
/// Only `Current` opens that reading, and only the l4 seat sampler
/// (`autotrust::seat_sample`) builds it: the release `_run` measured, the start
/// that measured it, and that start seen live under the pane before and after
/// the very capture it is judged with. Everything else is `Unproven`, which
/// reads every frame exactly as [`classify`] does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Release {
    /// No proof: an old or damaged record, no record, another start, or a
    /// reader that did not ask.
    #[default]
    Unproven,
    /// The release the live start measured of itself.
    Current(String),
}

/// The first codex release whose blank-row composer at rest reads Idle: the
/// first to draw `<key> to interrupt` in the hint row while an answer streams
/// with no status row (rust-v0.174.0 `stream_interrupt_key`), so a hint row
/// without it, and no status row, is a composer at rest.
pub const CODEX_BLANK_IDLE_FLOOR: [u64; 3] = [0, 174, 0];

impl Release {
    /// Whether this is a proven release at or above [`CODEX_BLANK_IDLE_FLOOR`],
    /// compared on its numeric core. `+build` metadata does not move it; a
    /// `-pre` release precedes its core, so `0.174.0-rc.1` is below the floor
    /// and `0.175.0-rc.1` above it.
    #[must_use]
    pub fn blank_idle_proven(&self) -> bool {
        let Self::Current(release) = self else {
            return false;
        };
        if !crate::toolversion::is_release(release) {
            return false;
        }
        let (core, pre) = match release.find(['-', '+']) {
            Some(at) => (&release[..at], release[at..].starts_with('-')),
            None => (release.as_str(), false),
        };
        let mut parts = [0_u64; 4];
        for (slot, part) in parts.iter_mut().zip(core.split('.')) {
            let Ok(value) = part.parse() else {
                return false;
            };
            *slot = value;
        }
        let floor = [
            CODEX_BLANK_IDLE_FLOOR[0],
            CODEX_BLANK_IDLE_FLOOR[1],
            CODEX_BLANK_IDLE_FLOOR[2],
            0,
        ];
        if pre { parts > floor } else { parts >= floor }
    }
}

/// [`classify`] for a seat whose start proof is `release`.
#[must_use]
pub fn classify_seat(capture: &str, tool: ToolKind, release: &Release) -> HarnessState {
    read_frame_seat(capture, tool, release).map_or(HarnessState::Unknown, |frame| frame.state)
}

/// [`read_frame`] for a seat whose start proof is `release`: the same reading,
/// and where that reading recognizes no frame, codex's blank-row composer at
/// rest reads Idle when the release is proven at or above the floor
/// ([`Release::blank_idle_proven`]). Every verdict `read_frame` gives stands.
#[must_use]
pub fn read_frame_seat(capture: &str, tool: ToolKind, release: &Release) -> Option<FrameReading> {
    read_frame(capture, tool).or_else(|| {
        (reads_release(tool) && release.blank_idle_proven() && codex_blank_at_rest(capture))
            .then_some(FrameReading {
                state: HarnessState::Idle,
                current: None,
            })
    })
}

/// Whether a seat of `tool` has a frame reading its release gates (codex's
/// blank-row composer at rest): a sampler asks no process of any other seat.
#[must_use]
pub fn reads_release(tool: ToolKind) -> bool {
    matches!(tool.input_model(), InputModel::StyleDelimited)
}

/// The codex setting whose binding a blank-row reading needs: with no key
/// bound, a streaming answer draws `? for shortcuts` where its interrupt hint
/// would be, exactly as a composer at rest does (codex 0.174.0, measured).
const CODEX_INTERRUPT_KEY: &str = "tui.keymap.chat.interrupt_turn";

/// The bindings whose interrupt hint was measured under a blank-row stream.
const CODEX_MEASURED_INTERRUPT: [&str; 2] = ["esc", "f12"];

/// Whether the argv a codex start executes binds its interrupt key itself:
/// the LAST command-line override of [`CODEX_INTERRUPT_KEY`] (codex applies
/// them in order, over every config file) is the literal pair
/// `-c tui.keymap.chat.interrupt_turn=esc` (or `=f12`), two words. Every doubt
/// is no: a later override of the key or of a table holding it in any spelling
/// codex accepts (`-c`, attached `-c<value>` or `-c=<value>`, `--config`,
/// `--config=`), another value or spelling, a word after `--`, or any other
/// word that names the key. ae never adds the override: it reads the owner's command.
#[must_use]
pub fn codex_interrupt_bound(argv: &[String]) -> bool {
    let shadows = |key: &str| {
        let key = key.trim();
        key == CODEX_INTERRUPT_KEY
            || CODEX_INTERRUPT_KEY
                .strip_prefix(key)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    let mut bound = false;
    let mut words = argv.iter().skip(1);
    while let Some(word) = words.next() {
        // The override's value, and whether it is the agreed two-word pair.
        let (setting, literal) = match word.as_str() {
            "--" => return bound && words.all(|word| !word.contains("interrupt_turn")),
            "-c" | "--config" => {
                let Some(setting) = words.next() else {
                    return false;
                };
                (setting.as_str(), word == "-c")
            }
            other => {
                let Some(setting) = other.strip_prefix("--config=").or_else(|| {
                    other
                        .strip_prefix("-c")
                        .map(|value| value.strip_prefix('=').unwrap_or(value))
                }) else {
                    if other.contains("interrupt_turn") {
                        return false;
                    }
                    continue;
                };
                (setting, false)
            }
        };
        let key = setting.split_once('=').map_or(setting, |(key, _)| key);
        if shadows(key) {
            bound = literal
                && setting
                    .strip_prefix(CODEX_INTERRUPT_KEY)
                    .and_then(|rest| rest.strip_prefix('='))
                    .is_some_and(|value| CODEX_MEASURED_INTERRUPT.contains(&value));
        } else if setting.contains("interrupt_turn") {
            return false;
        }
    }
    bound
}

/// Whether `capture` is codex's blank-row composer at rest, as 0.174.0 and
/// later draw it: a frame [`codex_hinted_cut`] cuts, whose hint row is the
/// agents hint and not an interrupt hint, with no row above the composer that
/// a running turn draws there: a status row (`codex_status`, the MCP startup
/// row included) or one the status reader doubts (`codex_status_doubt`: a
/// spinner, a cut or counted row), or a queued or pending-input header. The
/// 0.174.0 fixtures measure each of those (`.local/codexblank/evidence.md`). A
/// user message that only quotes `to interrupt` is no such row; a transcript
/// row that reads as one fails closed: the frame stays unread.
fn codex_blank_at_rest(capture: &str) -> bool {
    const PENDING: [&str; 2] = [
        "• Queued follow-up inputs",
        "• Messages to be submitted after next tool call",
    ];
    // A lossy capture decodes each invalid byte as U+FFFD, which can erase a
    // status row's counter or a header's bullet: only bytes that decoded
    // exactly (no U+FFFD anywhere) may open this reading.
    if capture.contains(char::REPLACEMENT_CHARACTER) {
        return false;
    }
    let main = main_thread(capture);
    let capture = main.as_ref();
    let Some((_, hint)) = codex_hinted_cut(capture) else {
        return false;
    };
    // A narrow pane drops the interrupt hint before the agents label: only the
    // whole `← for agents · ? for shortcuts` row is a composer at rest.
    if codex_interrupt_hint(&hint)
        || !codex_agents_hint(&hint)
        || !hint.starts_with(CODEX_AT_REST_HINT)
    {
        return false;
    }
    let rows: Vec<String> = capture.lines().map(codex_drawn).collect();
    let Some(prompt) = rows
        .iter()
        .position(|row| codex_placeholder(&normalized_row(row)))
    else {
        return false;
    };
    !rows[..prompt].iter().any(|row| {
        let row = normalized_row(row);
        codex_status(&row)
            || codex_status_doubt(&row)
            || PENDING.iter().any(|header| row.starts_with(header))
    })
}

/// Whether `capture` reads Busy on codex's status row alone: the verdict rests
/// on `(<elapsed> • <key> to interrupt)`, whose elapsed counter a live codex
/// redraws every second. The interrupt hint of a streaming answer, a service
/// wait and every other harness's frame carry no such counter.
#[must_use]
pub fn counted_busy(capture: &str, tool: ToolKind) -> bool {
    matches!(tool.input_model(), InputModel::StyleDelimited)
        && read_frame(capture, tool).is_some_and(|frame| {
            frame.state == HarnessState::Busy && frame.current.as_deref().is_some_and(codex_status)
        })
}

/// Whether the running turn itself shows an elapsed counter. An earlier
/// turn's duration or text inside the composer cannot prove a frozen turn.
#[must_use]
pub fn turn_has_counter(capture: &str, tool: ToolKind) -> bool {
    match tool.refresh_reads() {
        RefreshReads::StatusLine => counted_busy(capture, tool),
        RefreshReads::ModeRow => {
            let rows = claude_rows(capture);
            let Some((prompt, _)) = claude_box(&rows) else {
                return false;
            };
            // A queued message can hide the empty prompt that read_claude
            // needs. Read the same nearest output above the drawn box.
            rows[..prompt]
                .iter()
                .rev()
                .map(|row| normalized_row(row))
                .find(|row| !row.is_empty() && !claude_chrome(row))
                .is_some_and(|row| claude_spinner(&row) && spinner_time(&row))
        }
        RefreshReads::None => false,
    }
}

/// Whether the grammar [`classify`] routes this tool to is the frame the tool
/// draws. Muse is routed to claude's grammar and draws its own frame.
#[must_use]
pub fn observable(tool: ToolKind) -> bool {
    matches!(
        (tool.input_model(), tool.adapter().identity),
        (InputModel::BorderDelimited, IdentitySpec::BorderComposer)
            | (InputModel::StyleDelimited, IdentitySpec::StyleFooter)
    )
}

/// Whether the current modeled input box contains a human draft.
#[must_use]
pub fn has_human_draft(capture: &str, tool: ToolKind) -> bool {
    let model = tool.input_model();
    match model {
        InputModel::StyleDelimited => {
            let Some(frame) = codex_frame(capture) else {
                return false;
            };
            codex_footer(&frame.footer)
                && !frame.above.as_deref().is_some_and(codex_modal)
                && !codex_placeholder(&frame.prompt)
                && frame
                    .prompt
                    .strip_prefix('›')
                    .is_some_and(|input| !crate::deliver::region::is_furniture(input))
        }
        InputModel::BorderDelimited if observable(tool) => {
            ClaudePane::read(capture).is_some_and(|pane| {
                pane.input()
                    .is_some_and(|row| row != "❯" && !claude_failure_hint_row(row))
            })
        }
        InputModel::BorderDelimited => {
            let lines = claude_lines(capture);
            lines
                .iter()
                .rposition(|line| line.starts_with('❯'))
                .is_some_and(|index| {
                    claude_input_frame(&lines, index)
                        && lines[index] != "❯"
                        && !claude_failure_hint_row(&lines[index])
                })
        }
        InputModel::Unmodelled => false,
    }
}

/// Claude Code's voice dictation, as the rows around its composer draw it: the
/// ONE recording predicate that frame classification ([`classify`] reads an
/// active dictation as [`HarnessState::Busy`]), every delivery gate and the
/// app panel's mic share. Transcript and draft rows never count, and neither
/// does the `🧠` status row, whose words are the user's own status line.
///
/// Claude Code 2.1.332, measured on its hold mode: two Space key events end
/// the `⏵` mode row with ` · keep holding…` ([`Self::Warming`]). The owner's
/// microphone capture measured the other states on the row directly above the
/// box's upper border ([`measured_upper`]): `listening…` with one waveform bar
/// in the box, `⏺ REC · tap to send` and `Transcribing…`. Below the box only
/// the warmup is measured: every other voice word in the mode row keeps a conservative
/// fallback and reads [`Self::Transcribing`], so an unmeasured state fails
/// closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dictation {
    /// A Claude composer whose footer names no voice state. Voice in hold
    /// mode, in tap mode and off draw this same frame: it proves no setting.
    Clear,
    /// Hold mode counts Space key events toward a recording.
    Warming,
    /// A hold-mode recording, MEASURED: the hold label above the box and the
    /// waveform bar in it, alone or after interim text (a styled capture
    /// proves the interim shape). Only this state is a recording a key could
    /// keep.
    Holding,
    /// A tap-mode recording, MEASURED: `⏺ REC · tap to send` above the box.
    Tapping,
    /// Claude transcribes a dictation (MEASURED: `Transcribing…` above the
    /// box), an unmeasured voice word in the mode row, or a hold that
    /// shows only one half of its measured frame: no key may reach the pane.
    Transcribing,
    /// No Claude composer footer this reading can classify.
    Unread,
}

impl Dictation {
    /// Whether a dictation may be running, so no delivery may paste or press.
    #[must_use]
    pub const fn active(self) -> bool {
        matches!(
            self,
            Self::Warming | Self::Holding | Self::Tapping | Self::Transcribing
        )
    }
}

/// The measured hold-mode warmup suffix of the mode row.
const VOICE_WARMING: &str = " · keep holding…";
/// The measured labels on the row above the box ([`measured_upper`]). Below
/// the box `Transcribing…` and the other voice words only fail closed.
const VOICE_HOLDING: &str = "listening…";
const VOICE_TAPPING: &str = "⏺ REC · tap to send";
const VOICE_TRANSCRIBING: &str = "Transcribing…";
/// Words that name voice in the mode row in a way no state above measures.
const VOICE_WORDS: [&str; 8] = [
    "listen",
    "record",
    "transcrib",
    "holding",
    "dictat",
    "voice",
    "microphone",
    "speak",
];

/// The dictation state of the Claude Code frame `capture`: plain rows, or a
/// styled capture (`capture-pane -e`). A styled capture is read on the rows
/// [`crate::sgr`] prints from it, and its foreground runs decide whether a
/// `listening…` box proves a recording ([`styled_hold`]); the plain one-bar
/// rule then does not apply. Every other tool reads [`Dictation::Unread`]:
/// Muse draws the same box with no voice, so the tool's identity decides,
/// never its input model.
#[must_use]
pub fn dictation(capture: &str, tool: ToolKind) -> Dictation {
    if !tool.dictates() {
        return Dictation::Unread;
    }
    if capture.contains('\u{1b}') {
        return styled_dictation(capture, tool);
    }
    printed_dictation(capture, None)
}

/// [`dictation`] of a styled capture alone: the read a key may follow. A plain
/// capture cannot tell the interim text's colours apart, so it reads
/// [`Dictation::Unread`] here, whatever it shows.
#[must_use]
pub fn styled_dictation(capture: &str, tool: ToolKind) -> Dictation {
    if !tool.dictates() || !capture.contains('\u{1b}') {
        return Dictation::Unread;
    }
    let segments = crate::sgr::parse(capture);
    printed_dictation(&crate::sgr::plain_rows(&segments), Some(&segments))
}

/// [`dictation`] on the printed rows `capture`, with the styled runs they were
/// printed from when the capture had any.
fn printed_dictation(capture: &str, styled: Option<&[Segment]>) -> Dictation {
    // Keep status text, including another ❯ or voice words, out of both
    // reads. A scrolled box or paste chip still has its own footer below.
    if let Some(pane) = ClaudePane::read(capture) {
        return measured_upper(&pane.rows[..=pane.lower], styled)
            .or_else(|| voice_row(pane.mode()))
            .unwrap_or(Dictation::Clear);
    }
    let lines = claude_lines(capture);
    let Some(top) = claude_box_anchor(&lines) else {
        return Dictation::Unread;
    };
    // A scrolled box on the capture's first row leaves no row for a voice
    // label above it: nothing proves the pane clear.
    if top == 0 && claude_scroll_border(&lines[top], SCROLL_ABOVE) {
        return Dictation::Unread;
    }
    let Some(bottom) = lines[top + 1..]
        .iter()
        .position(|line| claude_box_bottom(line))
        .map(|at| top + 1 + at)
    else {
        return Dictation::Unread;
    };
    if let Some(state) = measured_upper(&claude_rows(capture), styled) {
        return state;
    }
    let footer: Vec<&str> = lines[bottom + 1..]
        .iter()
        .map(AsRef::as_ref)
        .filter(|row: &&str| !row.starts_with('🧠'))
        .collect();
    if let Some(state) = footer
        .iter()
        .rev()
        .find(|row| claude_mode(row) || row.starts_with("-- "))
        .and_then(|row| voice_row(row))
    {
        return state;
    }
    let readable = footer
        .last()
        .is_some_and(|row| claude_mode(row) || *row == CLAUDE_PASTE_HINT)
        && footer
            .iter()
            .all(|row| claude_chrome(row) || claude_limit_footer(row) || *row == CLAUDE_PASTE_HINT);
    if readable {
        Dictation::Clear
    } else {
        Dictation::Unread
    }
}

/// The measured voice states above the box (Claude Code 2.1.332, the owner's
/// microphone capture of 2026-11-26; fixtures `claude-voice-holding-*`,
/// `claude-voice-speaking-*`, `claude-voice-tap-*` and
/// `claude-voice-transcribing-*`), read on PHYSICAL rows, because a blank row
/// between a label and the border breaks the frame and [`clean_lines`] would
/// drop it. The current box's first row is the last row that starts with `❯`,
/// and its upper border is the row directly above it; a box scrolled past its
/// `❯` row starts under its scrolled upper border ([`claude_scroll_border`]).
/// A label stands alone and right-aligned on the row directly above that
/// border, whatever the box holds:
///
/// * `⏺ REC · tap to send` is a tap recording, [`Dictation::Tapping`];
/// * `Transcribing…` is the insert on its way, [`Dictation::Transcribing`];
/// * `listening…` plus one waveform bar (U+2581-U+2588, the vendor
///   renderer's alphabet) right after `❯` and its space in a ONE-row box (the
///   lower border directly below), is the recording, [`Dictation::Holding`]:
///   a draft of several rows whose first row is a bar is no waveform. A
///   styled capture proves the recording by its runs instead
///   ([`styled_hold`]), which also reads interim text before the bar;
/// * `listening…` alone (reduced motion draws no bar, or the box holds a
///   draft) still blocks every key, but it is no proof of a recording:
///   [`Dictation::Transcribing`];
/// * a bar with the border on the capture's first row has its label clipped,
///   so the pane cannot be proved clear: [`Dictation::Transcribing`]. A
///   one-glyph draft in such a capture is the accepted false positive.
///
/// `None` when the rows show none of these, so the footer rules decide.
fn measured_upper(rows: &[&str], styled: Option<&[Segment]>) -> Option<Dictation> {
    let (prompt, top) = box_top(rows)?;
    let bottom = rows[prompt + 1..]
        .iter()
        .position(|row| claude_box_bottom(&normalized_row(row)))
        .map(|at| prompt + 1 + at);
    let wave = match styled {
        Some(segments) => bottom.is_some_and(|bottom| styled_hold(segments, prompt, bottom)),
        None => bottom == Some(prompt + 1) && lone_bar(&normalized_row(rows[prompt])),
    };
    let Some(above) = top.checked_sub(1) else {
        return wave.then_some(Dictation::Transcribing);
    };
    match right_label(rows[above])? {
        VOICE_HOLDING if wave => Some(Dictation::Holding),
        VOICE_HOLDING | VOICE_TRANSCRIBING => Some(Dictation::Transcribing),
        VOICE_TAPPING => Some(Dictation::Tapping),
        _ => None,
    }
}

/// The physical rows of the current box's first row (the last row that starts
/// with `❯`) and of its upper border directly above it, or `None` when that
/// row is no Claude border.
fn box_top(rows: &[&str]) -> Option<(usize, usize)> {
    let rows: Vec<Cow<'_, str>> = rows.iter().map(|row| normalized_row(row)).collect();
    let anchor = claude_box_anchor(&rows)?;
    if claude_scroll_border(&rows[anchor], SCROLL_ABOVE) {
        // The box's first visible row sits directly under its scrolled border.
        return (anchor + 1 < rows.len()).then_some((anchor + 1, anchor));
    }
    let top = anchor.checked_sub(1)?;
    claude_border(&rows[top]).then_some((anchor, top))
}

/// The arrow Claude Code 2.1.336 draws in the upper border of a box whose
/// first rows are scrolled out of view, and the one in the lower border of a
/// box whose last rows are.
const SCROLL_ABOVE: char = '↑';
const SCROLL_BELOW: char = '↓';

/// Whether `line` (a normalized row) is the border Claude Code 2.1.336 and
/// 2.1.337 draw when the box scrolls a draft taller than its visible rows:
/// `─── ↑ 4 more ───…` above, `─── ↓ 4 more ───…` below (measured 2026-12-05,
/// fixtures `claude-scrolled-*`). Claude Code 2.1.353 draws a session title at
/// the end of the upper one (measured 2026-12-22, fixtures `unknownframe/`).
pub(crate) fn claude_scroll_border(line: &str, arrow: char) -> bool {
    let Some(rest) = line
        .strip_prefix("─── ")
        .and_then(|rest| rest.strip_prefix(arrow))
        .and_then(|rest| rest.strip_prefix(' '))
    else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0
        && rest
            .get(digits..)
            .and_then(|tail| tail.strip_prefix(" more "))
            .is_some_and(|tail| claude_border(tail) || (arrow == SCROLL_ABOVE && title_tail(tail)))
}

/// Whether `tail` ends a titled rule: rule cells or none, a blank, the title,
/// and the ` ─` that closes the row.
fn title_tail(tail: &str) -> bool {
    tail.strip_suffix(" ─")
        .and_then(|head| head.trim_start_matches('─').strip_prefix(' '))
        .is_some_and(|title| !title.trim().is_empty())
}

/// The row the current Claude box is found by: the last `❯` row, or, when the
/// box scrolled that row out of view, its scrolled upper border. A scrolled
/// border below the last `❯` row is the live box's, because a transcript `❯`
/// row sits above the box. A `❯` row below a scrolled border is the box's own
/// `❯` row only when a plain rule fences it; otherwise it is a draft row that
/// starts with `❯`, and the scrolled border stays the anchor.
fn claude_box_anchor<S: AsRef<str>>(lines: &[S]) -> Option<usize> {
    let prompt = lines
        .iter()
        .rposition(|line| line.as_ref().starts_with('❯'));
    let scrolled = lines
        .iter()
        .rposition(|line| claude_scroll_border(line.as_ref(), SCROLL_ABOVE));
    match (prompt, scrolled) {
        (Some(prompt), Some(scrolled))
            if scrolled < prompt
                && prompt
                    .checked_sub(1)
                    .is_some_and(|above| claude_border(lines[above].as_ref())) =>
        {
            Some(prompt)
        }
        (_, Some(scrolled)) => Some(scrolled),
        (prompt, None) => prompt,
    }
}

/// Whether `line` closes a Claude box: its plain lower border or a scrolled one.
fn claude_box_bottom(line: &str) -> bool {
    claude_border(line) || claude_scroll_border(line, SCROLL_BELOW)
}

/// The text of `row` when it stands alone and right-aligned, as the measured
/// labels above the box do, or `None` when the row starts at its first column.
fn right_label(row: &str) -> Option<&str> {
    let row = row.trim_end_matches([' ', '\t', '\r', '\u{a0}']);
    let label = row.trim_start_matches([' ', '\u{a0}']);
    (label.len() != row.len()).then_some(label)
}

/// Whether the measured `Transcribing…` label stands above the box of the
/// Claude Code frame `capture` (plain or styled): the insert is on its way.
/// [`Dictation::Transcribing`] is wider, because it also blocks every
/// lookalike (a label-only hold, a clipped bar, a voice word in the mode row).
/// This reading accepts the measured label alone, as the evidence that a
/// transcript follows.
#[must_use]
pub fn transcribing(capture: &str) -> bool {
    let printed;
    let capture = if capture.contains('\u{1b}') {
        printed = crate::sgr::plain_rows(&crate::sgr::parse(capture));
        printed.as_str()
    } else {
        capture
    };
    let rows = claude_rows(capture);
    box_top(&rows)
        .and_then(|(_, top)| top.checked_sub(1))
        .and_then(|above| right_label(rows[above]))
        == Some(VOICE_TRANSCRIBING)
}

/// One bar of the vendor waveform renderer's alphabet (U+2581-U+2588).
const fn waveform_bar(glyph: char) -> bool {
    matches!(glyph, '\u{2581}'..='\u{2588}')
}

/// Whether the printed composer row `row` is `❯`, its space and one bar.
fn lone_bar(row: &str) -> bool {
    row.strip_prefix("❯ ").is_some_and(|rest| {
        let mut bars = rest.chars();
        matches!((bars.next(), bars.next()), (Some(bar), None) if waveform_bar(bar))
    })
}

/// The foreground Claude Code 2.1.332 paints interim transcript text in
/// (`38;5;246`, the owner's capture of 2026-11-27, fixture
/// `claude-voice-interim-*`).
const INTERIM_FG: Fg = Fg::Indexed(246);

/// One printed character of a styled box row, and where it sits.
#[derive(Debug, Clone, Copy)]
struct Cell {
    glyph: char,
    fg: Option<Fg>,
    row: usize,
    column: usize,
}

/// A blank cell: a space, a tab or a no-break space.
const fn blank(glyph: char) -> bool {
    matches!(glyph, ' ' | '\t' | '\u{a0}')
}

/// Whether the box rows `prompt..bottom` of the styled `segments` show a live
/// hold (Claude Code 2.1.332, the owner's captures of 2026-11-26 and
/// 2026-11-27). The last visible character of the box is one waveform bar
/// painted in an explicit foreground, and either:
///
/// * it stands alone right after `❯` and its space in a ONE-row box, or
/// * it follows interim text directly, on the box's last row. The interim
///   text runs from the first row (after `❯` and its space) over any
///   continuation rows (indented two columns). Every character of it, inner
///   spaces included, is painted in [`INTERIM_FG`], and the bar is painted in
///   another foreground, so the bar is a run of its own.
///
/// A finished insert (the default foreground), a bar in a draft, a bar inside
/// the interim run, a gap before the bar or text after it proves nothing.
/// The SGR state carries across rows, as tmux writes it, so a continuation
/// row may start in the interim colour without restating it.
fn styled_hold(segments: &[Segment], prompt: usize, bottom: usize) -> bool {
    let mut cells: Vec<Cell> = Vec::new();
    for row in prompt..bottom {
        let chars: Vec<(char, Option<Fg>)> = segments
            .iter()
            .filter(|segment| segment.line == row)
            .flat_map(|segment| segment.text.chars().map(|glyph| (glyph, segment.fg)))
            .collect();
        let lead = if row == prompt {
            matches!(chars.as_slice(), [('❯', _), (' ' | '\u{a0}', _), ..])
        } else {
            matches!(chars.as_slice(), [(' ', _), (' ', _), (third, _), ..] if !blank(*third))
        };
        if !lead {
            return false;
        }
        let mut visible = (2..chars.len()).filter(|&at| !blank(chars[at].0));
        if let Some(first) = visible.next() {
            let last = visible.next_back().unwrap_or(first);
            cells.extend((first..=last).map(|column| Cell {
                glyph: chars[column].0,
                fg: chars[column].1,
                row,
                column,
            }));
        }
    }
    let Some(bar) = cells.pop() else {
        return false;
    };
    if !waveform_bar(bar.glyph) || bar.fg.is_none() {
        return false;
    }
    let Some(before) = cells.last() else {
        return bottom == prompt + 1 && bar.column == 2;
    };
    bar.fg != Some(INTERIM_FG)
        && cells
            .iter()
            .all(|cell| !waveform_bar(cell.glyph) && cell.fg == Some(INTERIM_FG))
        && before.row == bar.row
        && !blank(before.glyph)
}

/// Only Claude's mode row can name voice below the box. An agent's task
/// and a user's status line can carry any words, including "invoice".
fn voice_row(row: &str) -> Option<Dictation> {
    let row = row.strip_prefix(CLAUDE_INSERT).unwrap_or(row);
    let mode = row
        .strip_prefix("-- ")
        .and_then(|vim| vim.split_once(" -- "))
        .map_or(row, |(_, rest)| rest);
    if !mode.starts_with(['⏵', '⏸']) {
        return None;
    }
    if row.starts_with('⏵') && row.ends_with(VOICE_WARMING) {
        return Some(Dictation::Warming);
    }
    if row.contains(VOICE_TRANSCRIBING) {
        return Some(Dictation::Transcribing);
    }
    let lower = row.to_lowercase();
    let named = VOICE_WORDS.iter().any(|word| lower.contains(word))
        || row.split_whitespace().any(|word| word == "REC");
    named.then_some(Dictation::Transcribing)
}

/// A placeholder claude draws in the input row of an EMPTY box.
pub(crate) struct Hint {
    /// The exact text, measured.
    pub(crate) text: &'static str,
    /// The turn ae sent is in claude's queue behind a running one.
    pub(crate) queued: bool,
}

/// Claude Code 2.1.330 and 2.1.358 placeholders (fixtures under
/// `tests/fixtures/claude-composer` and `claude-api-error`). A string absent here is
/// unmeasured, so it reads as a draft: ae never guesses a placeholder. The
/// styled composer read (`deliver::region`) takes this table downward, and the
/// plain read below takes its failure hints.
pub(crate) const CLAUDE_HINTS: [Hint; 6] = [
    Hint {
        text: "Press up to edit queued messages",
        queued: true,
    },
    // After a failed turn that a resend can cure (a Mac sleep, an overload).
    Hint {
        text: "Resend your message to try again",
        queued: false,
    },
    Hint {
        text: "Send a message to try again",
        queued: false,
    },
    // After a failed turn that needs a fix first (a login, a model switch).
    Hint {
        text: "Once fixed, resend your message",
        queued: false,
    },
    Hint {
        text: "Once fixed, send a message",
        queued: false,
    },
    // After a request claude cannot send as it is.
    Hint {
        text: "Run /rewind to go back",
        queued: false,
    },
];

/// Whether `row` is a claude box row holding only a post-failure hint
/// (`❯ Resend your message to try again`) as a PLAIN capture shows it. The
/// queue hint is not one: it belongs to a turn that is still running.
///
/// Named residual: a plain capture has no rendering, so a person who TYPED
/// exactly those words reads as no draft for the idle clock and the pane
/// mark. Every send re-reads the styled box (`deliver::region`) and holds
/// on typed text.
fn claude_failure_hint_row(row: &str) -> bool {
    let Some(rest) = row.strip_prefix('❯') else {
        return false;
    };
    let rest = rest.replace('\u{a0}', " ");
    let rest = rest.trim_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']);
    CLAUDE_HINTS
        .iter()
        .any(|hint| !hint.queued && hint.text == rest)
}

/// Extract model and effort independently from the positively bounded current
/// frame, except that a claude suffix which is no effort proves no model. This
/// never searches transcript text or historical rows.
#[must_use]
pub fn current_identity(capture: &str, tool: ToolKind) -> HarnessIdentity {
    match tool.adapter().identity {
        IdentitySpec::BorderComposer => current_claude_identity(capture),
        IdentitySpec::StyleFooter => current_codex_identity(capture),
        IdentitySpec::RuleFooter => current_muse_identity(capture),
        IdentitySpec::RailStatus => current_opencode_identity(capture),
        IdentitySpec::BorderText => current_grok_identity(capture),
        IdentitySpec::TrailingLabel => current_agy_identity(capture),
        // Gemini CLI has no measured frame, and no other tool's frame
        // grammar is modelled: unknown, never a guess.
        IdentitySpec::Unmodelled => HarnessIdentity::default(),
    }
}

/// The identity this capture proves, gated on the tool's own live-composer
/// signal in the SAME capture — the module doc's WIRING OBLIGATION.
///
/// A caller that will SHOW the answer takes this; the drift observer keeps
/// the ungated [`current_identity`], because those are different questions:
/// what the frame says, versus what this frame currently is.
#[must_use]
pub fn observed_identity(capture: &str, tool: ToolKind) -> HarnessIdentity {
    if composer_present(capture, tool) {
        current_identity(capture, tool)
    } else {
        HarnessIdentity::default()
    }
}

/// Whether `capture` proves this tool's own composer is drawn on it.
///
/// Per identity class, because the classes differ in what they already prove:
///
/// - claude and codex need NOTHING added: their grammars already require the
///   live input box in the same capture. Asking [`crate::deliver::region`]
///   again would also be WRONG for codex, whose `StyleDelimited` composer is
///   found by SGR weight — the watchdog captures PLAIN, so that read answers
///   `Unreadable` on every live frame.
/// - muse draws a modelled box but carries no composed markers
///   ([`crate::tool::Composed::NONE`]), so `composed_ui` can never pass for
///   it. Its own input box is the signal instead, read STRUCTURALLY, which is
///   what survives a plain capture.
/// - opencode, grok and agy are unmodelled composers with measured markers,
///   which is what [`crate::deliver::region::composed_ui`] answers for, from
///   the adapter row as DATA rather than a per-tool branch here.
///
/// Named residual: for muse the ornament row this finds may sit ABOVE a
/// quoted footer, so the gate proves the composer is drawn on this frame, not
/// that the footer belongs to it. Fails CLOSED — an identity class with no
/// composer signal proves nothing.
fn composer_present(capture: &str, tool: ToolKind) -> bool {
    match tool.adapter().identity {
        IdentitySpec::BorderComposer | IdentitySpec::StyleFooter => true,
        IdentitySpec::RuleFooter => {
            crate::deliver::region::occupancy(capture, tool.input_model())
                != crate::deliver::region::Occupancy::Unreadable
        }
        IdentitySpec::RailStatus | IdentitySpec::BorderText | IdentitySpec::TrailingLabel => {
            crate::deliver::region::composed_ui(capture, tool.adapter().input.composed)
        }
        IdentitySpec::Unmodelled => false,
    }
}

/// Whether `value` is one of the efforts a harness frame may prove.
///
/// Published so the picker's roster fact validates against THIS list rather
/// than a second copy: the vocabulary is closed, so it IS the validation, and
/// a byte cap is only its width.
#[must_use]
pub fn is_effort_word(value: &str) -> bool {
    valid_effort(value)
}

/// Normalize one drawn row: a U+00A0 anywhere becomes a plain space, then
/// ASCII/NBSP whitespace is trimmed from the edges. Only a row carrying an
/// interior NBSP allocates; every other row stays borrowed.
fn normalized_row(line: &str) -> Cow<'_, str> {
    let trimmed = line.trim_matches([' ', '\t', '\r', '\u{a0}']);
    if trimmed.contains('\u{a0}') {
        Cow::Owned(trimmed.replace('\u{a0}', " "))
    } else {
        Cow::Borrowed(trimmed)
    }
}

/// Normalize matching input, dropping blank rows.
fn clean_lines(capture: &str) -> Vec<Cow<'_, str>> {
    capture
        .lines()
        .map(normalized_row)
        .filter(|line| !line.is_empty())
        .collect()
}

/// Every drawn row with blank rows KEPT, for the grammars that anchor on a
/// measured slack to the screen's last ink. `region::rail_box` measures that
/// distance the same way; dropping blanks would renumber it silently.
fn raw_lines(capture: &str) -> Vec<Cow<'_, str>> {
    capture.lines().map(normalized_row).collect()
}

/// The index of the last row carrying ink.
fn last_ink(rows: &[Cow<'_, str>]) -> Option<usize> {
    rows.iter().rposition(|row| !row.is_empty())
}

fn read_codex(capture: &str) -> Option<FrameReading> {
    let main = main_thread(capture);
    let capture = main.as_ref();
    if codex_service_wait(capture) {
        return Some(FrameReading {
            state: HarnessState::CodexServiceWait,
            current: None,
        });
    }
    codex_frame(capture)
        .filter(|frame| {
            codex_placeholder(&frame.prompt)
                && codex_footer(&frame.footer)
                && !frame.above.as_deref().is_some_and(codex_modal)
        })
        .and_then(|frame| frame.turn)
        // A blank-row frame `codex_frame` cannot cut: its status rows are not
        // read, only an interrupt hint under its footer proves a turn.
        .or_else(|| codex_hint_turn(&codex_hinted_cut(capture)?.1))
}

/// Codex's self-continuing service wait replaces the composer. The vendor's
/// numbered options sit between a known heading and the exact footer at the
/// bottom of the screen. A menu quoted above a live composer cannot match.
/// The two headings and optional Retry come from the 0.152.1 and 0.170.0
/// rendered snapshots under `tests/fixtures/harness-state/`.
pub(crate) fn codex_service_wait(capture: &str) -> bool {
    const FOOTER: &str = "No action is required. Codex will keep waiting, and this menu will close when the response is ready.";
    let capture = capture.trim_end();
    if !capture.ends_with("ready.") {
        return false;
    }
    // The ten rows of the wide menu can wrap further on a narrow pane.
    let mut rows = capture
        .lines()
        .rev()
        .take(24)
        .map(str::trim)
        .filter(|row| !row.is_empty());
    if !codex_wrapped_text(&mut rows, FOOTER) {
        return false;
    }

    let mut selected = false;
    let mut choices = rows.by_ref().map(|row| {
        if let Some(choice) = row.strip_prefix('›') {
            selected = true;
            choice.trim_start()
        } else {
            row
        }
    });
    let retry = match choices.next() {
        Some("3. Learn more")
            if choices.next() == Some("2. Dismiss and keep waiting")
                && choices.next() == Some("1. Retry with a faster model") =>
        {
            true
        }
        Some("2. Learn more") if choices.next() == Some("1. Dismiss and keep waiting") => false,
        _ => return false,
    };
    let has_title = |title, retry_copy| {
        let mut rows = rows.clone();
        (!retry || codex_wrapped_text(&mut rows, retry_copy))
            && codex_wrapped_text(&mut rows, title)
    };
    selected
        && (has_title(
            "Giving this request a little extra thought",
            "If you'd rather not wait, retry with a faster model. It may be less capable of handling complex requests.",
        ) || has_title(
            "Our systems are thinking a bit more about this request before responding.",
            "Hang tight or retry with a faster model for a quicker response, though it may be less capable of handling complex requests.",
        ))
}

/// Consume one vendor paragraph from the bottom up, across word wraps.
fn codex_wrapped_text<'a>(rows: &mut impl Iterator<Item = &'a str>, mut text: &str) -> bool {
    for row in rows {
        if text == row {
            return true;
        }
        let Some(rest) = text
            .strip_suffix(row)
            .and_then(|prefix| prefix.strip_suffix(' '))
        else {
            return false;
        };
        text = rest;
    }
    false
}

/// The codex composer's placeholder, which it draws only while the box is empty.
const CODEX_PLACEHOLDER: &str = "› Ask Codex to do anything";

/// The one composer row [`classify`] reads as an empty box of `tool`'s harness:
/// claude's bare prompt, codex's placeholder. `None` for a tool whose frame has
/// no grammar here.
#[must_use]
pub(crate) fn empty_composer_row(tool: ToolKind) -> Option<&'static str> {
    match tool.input_model() {
        InputModel::BorderDelimited => Some("❯"),
        InputModel::StyleDelimited => Some(CODEX_PLACEHOLDER),
        InputModel::Unmodelled => None,
    }
}

/// The `└ Tip:` row codex 0.159 draws between the Working row and the composer.
const CODEX_TIP_ROW: &str = "└ Tip:";

/// Whether `row` is codex's Working line, the only row that proves a turn runs.
fn codex_working(row: &str) -> bool {
    row.starts_with("• Working (") && row.ends_with("esc to interrupt)")
}

/// The hint row codex 0.159 draws under the footer, alone or with a right-aligned
/// `⚠ N warning` cell; the only row [`codex_frame`] skips below the footer.
const CODEX_HINT_ROW: &str = "? for shortcuts";

/// Codex's composer, the first row of its footer, and what is over the composer.
struct CodexFrame {
    /// The nearest inked row above the composer, where a modal is looked for.
    above: Option<String>,
    prompt: String,
    footer: String,
    /// The turn the rows above the composer prove, with the row that proves it.
    /// `None` proves neither a running turn nor its absence.
    turn: Option<FrameReading>,
}

/// A row with more than blanks and dots from the idle starfield.
pub(crate) fn codex_ink(row: &str) -> bool {
    !crate::deliver::region::is_furniture(row)
}

/// Read `capture` as a codex frame — the one owner of how its rows are cut.
/// A [`codex_ruled_frame`] is cut at its rules; any other capture by the
/// blank-row layout's last two rows.
///
/// Codex's idle starfield paints braille dots over the rows around its
/// composer: a row of dots alone is dropped, and dots on the row above and on
/// the footer read as blanks, so neither the Working line nor the footer parse
/// can be broken by one. The composer row stays RAW, because a dot there may
/// stand in for a placeholder letter ([`codex_placeholder`]).
///
/// ONE trailing [`CODEX_HINT_ROW`] is set aside first, so the composer and
/// footer are still the last two rows under it, and ONE [`CODEX_TIP_ROW`] that
/// sits directly under the Working line is set aside too, so that line stays
/// the row above the composer. A row quoting either anywhere else is transcript
/// and moves nothing.
fn codex_frame(capture: &str) -> Option<CodexFrame> {
    let main = main_thread(capture);
    let capture = main.as_ref();
    if let Some(ruled) = codex_ruled_frame(capture) {
        return Some(ruled);
    }
    let mut lines: Vec<Cow<'_, str>> = clean_lines(capture)
        .into_iter()
        .filter(|line| codex_ink(line))
        .collect();
    if lines
        .last()
        .is_some_and(|line| line.starts_with(CODEX_HINT_ROW))
    {
        lines.pop();
    }
    if let [.., working, tip, _, _] = lines.as_slice()
        && braille_blanked(tip).starts_with(CODEX_TIP_ROW)
        && codex_working(&braille_blanked(working))
    {
        lines.remove(lines.len() - 3);
    }
    let (before, [prompt, footer]) = lines.as_slice().split_last_chunk::<2>()?;
    let above = before.last().map(|line| braille_blanked(line));
    let state = if above.as_deref().is_some_and(codex_working) {
        HarnessState::Busy
    } else {
        HarnessState::Idle
    };
    Some(CodexFrame {
        turn: Some(FrameReading {
            state,
            current: above.clone(),
        }),
        above,
        prompt: prompt.to_string(),
        footer: braille_blanked(footer),
    })
}

/// The most inked rows codex was measured drawing under a ruled composer, with
/// room to spare: a footer wrapped over three rows and its hint row, at 24
/// columns.
const CODEX_RULED_FOOTER_ROWS: usize = 8;

/// The footer starts here only if the remaining screen fits Codex's
/// indented status and hint rows.
fn codex_footer_head(under: &[String]) -> Option<&str> {
    let footer = under.first().filter(|row| !row.is_empty())?;
    let inked = under.iter().filter(|row| !row.is_empty());
    if inked.clone().count() > CODEX_RULED_FOOTER_ROWS
        || inked.clone().any(|row| !row.starts_with(' '))
    {
        return None;
    }
    Some(footer)
}

/// The frame codex 0.174 draws when it does not know the terminal's background:
/// the composer between two full-width rules and the footer directly under the
/// lower one. The rules cut it, so no footer word and no pane width is read.
///
/// The composer opens at the last row with a `›` in the first column. The footer
/// starts on the row on the lower rule, and every inked row from there down is
/// indented: anything else means the capture does not end at this composer. A
/// draft of several rows is one `prompt`, so it can never read as the
/// placeholder.
fn codex_ruled_frame(capture: &str) -> Option<CodexFrame> {
    let rows: Vec<String> = capture.lines().map(str::to_owned).collect();
    let prompt = codex_prompt(&rows)?;
    let lower = ruled_end(&rows, prompt)?;
    let under: Vec<String> = rows[lower + 1..]
        .iter()
        .map(|row| codex_drawn(row))
        .collect();
    let footer = codex_footer_head(&under)?;
    let input: Vec<Cow<'_, str>> = rows[prompt..lower]
        .iter()
        .map(|row| normalized_row(row))
        .collect();
    // `ruled_end` proved the upper rule, the row on the prompt.
    let over = &rows[..prompt - 1];
    let above = over
        .iter()
        .rev()
        .map(|row| braille_blanked(row))
        .find(|row| !row.is_empty());
    // While the answer streams codex draws no status row over the box, so the
    // last row under it is asked first.
    let turn = under
        .iter()
        .rev()
        .find(|row| !row.is_empty())
        .and_then(|row| codex_hint_turn(row))
        .or_else(|| codex_ruled_turn(over, above.as_deref()));
    Some(CodexFrame {
        turn,
        prompt: input.join("\n"),
        footer: braille_blanked(footer),
        above,
    })
}

/// What a measured codex frame whose box holds a draft says of the turn, read
/// from the ruled box's surroundings alone: the rows over its upper rule and
/// the footer under its lower rule. What the box holds is the payload proof's
/// question, not this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Staged {
    /// The Working row over the box, with only `└` detail rows between, and
    /// alone on the footer's last row [`CODEX_QUEUE_HINT`], or the Persistent
    /// cell of a release that draws one there: the turn runs and the box holds
    /// text (measured, `codex-working-draft-framed-*` and
    /// `codex-sleeping-draft-framed-*`).
    Working,
    /// The completion row directly over the box (`codex_completion`) and a
    /// footer with no hint row: the turn has ended and the box holds text
    /// (measured, `codex-idle-draft-framed-0.177.4-80x30`).
    Idle,
}

/// The footer row codex draws, in place of its shortcuts row, while a turn runs
/// and the box holds text.
const CODEX_QUEUE_HINT: &str = "tab to queue message";

/// The labels codex draws on the left of that row while the box is empty.
const CODEX_EMPTY_LABELS: [&str; 3] = [
    "← for agents · ? for shortcuts",
    "← for agents",
    "? for shortcuts",
];

/// The labels codex 0.180.0 draws on the left of that row while a Persistent turn
/// runs over an empty box: ` | ` where every other row has ` · ` (fixture
/// `codex-busy-persistent-fast-0.180.0-199x39`).
const CODEX_PIPED_LABELS: &str = "← for agents | ? for shortcuts";

/// Whether `row` is one of the hint rows codex draws under its box.
fn codex_hinted(row: &str) -> bool {
    let row = row.trim_start();
    row.starts_with("tab to queue")
        || row.starts_with("← for agents")
        || row.contains("for shortcuts")
}

/// What opens a label codex draws beside or under its hints in any state (its
/// footer and goal indicators, 0.177.4 and 0.178.0).
const CODEX_LABELS: [&str; 10] = [
    "Plan mode",
    "Pursuing goal",
    "Goal ",
    "IDE",
    "Shell mode",
    "NORMAL",
    "INSERT",
    "REPLACE",
    "Paste pending",
    "Side ",
];

/// Whether `row` carries a hint or a label of codex's, at its start or behind
/// any ` · `, rather than the footer head's own text.
fn codex_labelled(row: &str) -> bool {
    row.trim_start()
        .split(" · ")
        .any(|part| codex_hinted(part) || CODEX_LABELS.iter().any(|label| part.starts_with(label)))
        || ["∞", "⚠", "to interrupt", "for side", "context left"]
            .iter()
            .any(|word| row.contains(word))
}

/// The cells `text` fills at least: one for each character that fills exactly
/// one in every terminal, none for any other. A proof that a word did not fit
/// may count too little, never too much.
fn least_cells(text: &str) -> usize {
    text.chars()
        .filter(|ch| matches!(ch, ' '..='~' | '·' | '…' | 'À'..='ɏ'))
        .count()
}

/// Whether `row` goes on with the footer head row `above` it in a pane of
/// `width` cells: codex breaks the head only where the next word does not fit
/// (measured on every wrapped footer ae holds), and a head it cuts with `…` has
/// no next row.
fn codex_wraps(above: &str, row: &str, width: usize) -> bool {
    let word = row.trim_start().split(' ').next().unwrap_or_default();
    !above.ends_with('…') && least_cells(above) + 1 + least_cells(word) > width
}

/// Whether `rows` are codex's footer head and nothing else: each row two cells
/// in and without a gap, as codex draws every one, no hint among them, and each
/// after the first a wrapped one without a label. codex puts an input mode
/// (Plan, Shell, Vim) on a row of its own over the hint when both do not fit.
fn codex_head_alone(rows: &[String], width: usize) -> bool {
    rows.iter().all(|row| {
        row.strip_prefix("  ")
            .is_some_and(|text| !text.starts_with(' ') && !text.contains("  "))
            && !codex_hinted(row)
    }) && rows
        .windows(2)
        .all(|rows| codex_wraps(&rows[0], &rows[1], width) && !codex_labelled(&rows[1]))
}

/// Whether `footer` is one codex was measured to draw under an ended turn whose
/// box still holds text: its head, on as many rows as it needs, then the bare
/// Persistent cell exactly when `cell`, and the warning or none. Every other row
/// refuses, wherever it stands: it may say that a turn runs.
fn codex_ended_footer(footer: &[String], width: usize, cell: bool) -> bool {
    let only = if cell { "∞ Persistent" } else { "" };
    match footer.split_last() {
        Some((last, head)) if !head.is_empty() && codex_cells(last.trim_start()) == Some(only) => {
            codex_head_alone(head, width)
        }
        _ => !cell && codex_head_alone(footer, width),
    }
}

/// The cell codex 0.178.0 and 0.179.0 draw for a running Persistent turn: its
/// elapsed time, or that it sleeps (fixtures
/// `codex-working-persistent-fast-0.178.0-199x39`,
/// `codex-working-draft-framed-persistent-fast-0.178.0-199x39`). The bare
/// `∞ Persistent` was measured only after a turn had ended, and codex 0.180.0
/// draws it so still (`codex-idle-draft-framed-persistent-fast-0.180.0-199x39`).
fn codex_persistent_cell(cell: &str) -> bool {
    cell == "∞ Sleeping"
        || cell
            .strip_prefix("∞ Persistent (")
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(codex_elapsed)
}

/// The cell codex 0.180.0 draws for a running Persistent turn: its elapsed time
/// in place of the `∞ ` of 0.179.0, as `  Persistent (11s)` (fixtures
/// `codex-working-draft-framed-persistent-fast-0.180.0-199x39` and
/// `codex-busy-persistent-fast-0.180.0-199x39`). The two spaces cannot be told
/// from the padding that right-aligns the cell, so the readers see the cell
/// trimmed: a row with another lead, or none of its timer, is no cell. `∞ Sleeping`
/// was not measured in 0.180.0 and keeps its 0.178.0 reading only.
fn codex_running_cell(cell: &str) -> bool {
    cell.strip_prefix("Persistent (")
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(codex_elapsed)
}

/// Whether `cells` is what follows the piped labels of a running Persistent turn:
/// the 0.180.0 cell and, after ` | `, the warnings. Pipes go with that cell and
/// no other (`∞ Persistent (11s) | ⚠ …` and `Persistent (11s) · ⚠ …` were
/// never drawn).
fn codex_piped_cells(cells: &str) -> bool {
    let (cell, warning) = match cells.split_once(" | ⚠ ") {
        Some((cell, warning)) => (cell, Some(warning)),
        None => (cells, None),
    };
    codex_running_cell(cell) && warning.is_none_or(codex_warning)
}

/// The cells on the right of a footer row without the warning, which codex
/// draws last; `None` when what opens with `⚠` is no warning of codex's, or
/// follows something that is no cell.
fn codex_cells(cells: &str) -> Option<&str> {
    let Some((before, warning)) = cells.split_once("⚠ ") else {
        return Some(cells);
    };
    if !codex_warning(warning) {
        return None;
    }
    if before.is_empty() {
        return Some("");
    }
    before.strip_suffix(" · ")
}

/// Whether `text`, behind its `⚠ `, is the warning count as it was measured:
/// `1 warning · f2 to view`, `2 warnings · f2 to view`. The shorter forms codex
/// has for a narrow row, and one with another key, were not measured.
fn codex_warning(text: &str) -> bool {
    text.strip_suffix(" · f2 to view").is_some_and(|text| {
        text.split_once(' ').is_some_and(|(count, word)| {
            !count.is_empty()
                && count.bytes().all(|byte| byte.is_ascii_digit())
                && word == if count == "1" { "warning" } else { "warnings" }
        })
    })
}

/// Whether `last` is the footer's last row under an empty box in a turn a
/// steer knows the next row of: codex's own labels, then nothing but a warning,
/// and the Persistent cell exactly when `cell`. codex keeps every other label
/// (a goal, Plan mode, a side view, the IDE context) beside the queue hint,
/// where [`codex_staged`] would refuse it after the paste.
fn codex_empty_row(last: &str, cell: bool) -> bool {
    let Some(row) = last.strip_prefix("  ") else {
        return false;
    };
    if let Some(rest) = row.strip_prefix(CODEX_PIPED_LABELS).filter(|_| cell) {
        return rest.starts_with(' ') && codex_piped_cells(rest.trim_start());
    }
    let Some(rest) = CODEX_EMPTY_LABELS
        .iter()
        .find_map(|labels| row.strip_prefix(labels))
    else {
        return false;
    };
    (rest.is_empty() || rest.starts_with(' '))
        && codex_cells(rest.trim_start()).is_some_and(|only| {
            if cell {
                codex_persistent_cell(only)
            } else {
                only.is_empty()
            }
        })
}

/// Whether a turn under `footer` shows the Persistent cell of `rule`: the
/// footer head names the mode and the release draws one.
fn codex_draws_cell(footer: &[String], rule: PersistentFooter) -> bool {
    rule == PersistentFooter::Cell
        && footer
            .first()
            .and_then(|head| codex_footer_parts(head))
            .is_some_and(|(_, effort, _)| effort == CODEX_PERSISTENT)
}

/// [`Staged`] for `capture` of a release that draws its footer by `rule`, styled
/// (`capture-pane -e`) or plain: its escapes are dropped first, so both read
/// the same rows. `None` for every other frame: no ruled box, a row under the
/// lower rule that is not codex's `<model> <effort> · …` footer head, another
/// status row, a preview of waiting input, a hint that contradicts the row over
/// the box.
pub(crate) fn codex_staged(capture: &str, rule: PersistentFooter) -> Option<Staged> {
    let CodexRuled {
        over,
        footer,
        width,
        ..
    } = codex_ruled(capture)?;
    let cell = codex_draws_cell(&footer, rule);
    if codex_completion(over.first()?) {
        return codex_ended_footer(&footer, width, cell).then_some(Staged::Idle);
    }
    let (last, head) = footer.split_last()?;
    let last = last.trim_start();
    let staged = if cell {
        codex_persistent_cell(last) || codex_running_cell(last)
    } else {
        last == CODEX_QUEUE_HINT
    };
    let running = status_over(&over).is_some_and(codex_running);
    (running && staged && codex_head_alone(head, width)).then_some(Staged::Working)
}

/// Whether `capture` shows a codex that draws its footer by `rule` running a
/// turn over its ruled box while the box holds nothing: the Working row over the
/// box, with only `└` detail rows between, and a last footer row after which
/// [`codex_staged`] can read the paste ([`codex_empty_row`]; measured,
/// `codex-working-0.177.4-80x30`). Whether the box is empty is the composer
/// read's question, not this one.
pub(crate) fn codex_running_empty(capture: &str, rule: PersistentFooter) -> bool {
    let Some(CodexRuled {
        over,
        footer,
        width,
        ..
    }) = codex_ruled(capture)
    else {
        return false;
    };
    footer.split_last().is_some_and(|(last, head)| {
        status_over(&over).is_some_and(codex_running)
            && codex_empty_row(last, codex_draws_cell(&footer, rule))
            && codex_head_alone(head, width)
    })
}

/// The row, counting from 0, that [`codex_staged`] and [`codex_running_empty`]
/// read codex's box at in `capture`: the last one whose first cell is `›`.
/// The steer requires it to be the live prompt row the composer read finds.
pub(crate) fn codex_prompt_line(capture: &str) -> Option<usize> {
    codex_prompt(&codex_rows(&main_thread(capture)))
}

/// `capture`'s rows as plain text, each as [`codex_drawn`] reads it.
fn codex_rows(capture: &str) -> Vec<String> {
    crate::sgr::plain_text(capture)
        .lines()
        .map(codex_drawn)
        .collect()
}

/// The last of `rows` whose first cell is `›`.
fn codex_prompt(rows: &[String]) -> Option<usize> {
    rows.iter().rposition(|row| row.starts_with('›'))
}

/// The rows around codex's ruled box.
struct CodexRuled {
    /// The non-blank rows over its upper rule, nearest first.
    over: Vec<String>,
    /// The non-blank footer rows under its lower rule, never none.
    footer: Vec<String>,
    /// Ink after a gap can belong to a dialog below an older composer.
    contiguous: bool,
    /// The cells of its rules, which span the pane.
    width: usize,
}

/// [`CodexRuled`] of `capture`. `None` without a ruled box whose footer starts
/// with codex's `<model> <effort> · …` head and keeps within
/// [`CODEX_RULED_FOOTER_ROWS`] indented rows.
fn codex_ruled(capture: &str) -> Option<CodexRuled> {
    let rows = codex_rows(&main_thread(capture));
    let prompt = codex_prompt(&rows)?;
    let lower = ruled_end(&rows, prompt)?;
    let width = rule_cells(&rows[lower])?;
    if !rows
        .get(lower + 1)
        .is_some_and(|head| head.starts_with("  ") && codex_footer(head))
    {
        return None;
    }
    let kept = |rows: &[String]| -> Vec<String> {
        rows.iter().filter(|row| !row.is_empty()).cloned().collect()
    };
    let footer = kept(&rows[lower + 1..]);
    if footer.is_empty()
        || footer.len() > CODEX_RULED_FOOTER_ROWS
        || footer.iter().any(|row| !row.starts_with("  "))
    {
        return None;
    }
    let mut over = kept(&rows[..prompt.checked_sub(1)?]);
    over.reverse();
    Some(CodexRuled {
        contiguous: rows[lower + 1..]
            .iter()
            .take(footer.len())
            .all(|row| !row.is_empty()),
        over,
        footer,
        width,
    })
}

/// Codex's rows, its prompt's index and whether the box is empty, when [`codex_ruled`] reads it.
pub(crate) fn codex_box(capture: &str) -> Option<(Vec<String>, usize, bool)> {
    codex_ruled(capture).filter(|ruled| ruled.contiguous)?;
    let main = main_thread(capture);
    let rows = codex_rows(&main);
    let at = codex_prompt(&rows)?;
    let row = normalized_row(main.lines().nth(at)?);
    let empty = ruled_end(&rows, at) == Some(at + 1) && codex_placeholder(&row);
    Some((rows, at, empty))
}

/// The status row over codex's box: the nearest row `over` it that is no
/// indented `└` detail row.
fn status_over(over: &[String]) -> Option<&str> {
    over.iter()
        .map(String::as_str)
        .find(|row| !(row.starts_with("  ") && row.trim_start().starts_with("└ ")))
}

/// Codex's Working row as 0.177.4 draws it over a running turn: the row
/// [`codex_working`] accepts, or that row going on with ` · ` and what codex
/// adds there (`1 background terminal running · /ps to view…`, measured).
pub(crate) fn codex_running(row: &str) -> bool {
    codex_working(row)
        || (row.starts_with("• Working (")
            && row
                .split_once("esc to interrupt) · ")
                .is_some_and(|(_, rest)| !rest.is_empty()))
}

/// The row codex 0.177.4 draws under a finished turn's answer:
/// `  Worked for <duration> • <HH:MM>`, the duration one to three `<n>h`,
/// `<n>m`, `<n>s` words in that order (measured: `Worked for 3s • 21:20`).
pub(crate) fn codex_completion(row: &str) -> bool {
    let Some((duration, clock)) = row
        .strip_prefix("  Worked for ")
        .and_then(|rest| rest.split_once(" • "))
    else {
        return false;
    };
    let mut units = b"hms".iter();
    let words: Vec<&str> = duration.split(' ').collect();
    let measured = words.iter().all(|word| {
        let Some((&unit, digits)) = word.as_bytes().split_last() else {
            return false;
        };
        !digits.is_empty()
            && digits.len() <= 3
            && digits.iter().all(u8::is_ascii_digit)
            && units.any(|&next| next == unit)
    });
    let clock = clock.as_bytes();
    measured
        && (1..=3).contains(&words.len())
        && clock.len() == 5
        && clock[2] == b':'
        && [0, 1, 3, 4].iter().all(|&at| clock[at].is_ascii_digit())
}

/// The row that closes a ruled codex box: the first under the prompt that is a
/// rule as wide as the one directly over it. Codex draws both from the first
/// column and every draft row under the `›` indent, so a rule typed into the
/// box is neither. Whatever follows that row is footer, however it wraps and
/// whatever it says. `None` without such a pair.
pub(crate) fn ruled_end(rows: &[String], prompt_line: usize) -> Option<usize> {
    let width = rule_cells(rows.get(prompt_line.checked_sub(1)?)?)?;
    (prompt_line + 1..rows.len()).find(|&line| rule_cells(&rows[line]) == Some(width))
}

/// The width of a row that is a rule from its first column: U+2500 throughout,
/// a braille dot standing on a later cell being furniture.
fn rule_cells(row: &str) -> Option<usize> {
    let row = row.trim_end_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']);
    (row.starts_with('─') && row.chars().all(|ch| ch == '─' || is_braille(ch)))
        .then(|| row.chars().count())
}

/// What the rows over a ruled composer prove. Codex draws its status row, the
/// rows that detail it, the previews of input waiting for the turn, and then the
/// box; only a row from the first column heads one of those blocks, so the
/// nearest such row over the previews is the status row or the transcript.
///
/// A running status row is [`HarnessState::Busy`]. Anything else is
/// [`HarnessState::Idle`], judged by `nearest`, unless the head row looks like a
/// status row codex did not finish ([`codex_status_doubt`]) or input waits with
/// no running row over it: neither proves a seat at rest.
pub(crate) fn codex_ruled_turn(over: &[String], nearest: Option<&str>) -> Option<FrameReading> {
    let mut waiting = false;
    let mut head = None;
    for row in over.iter().rev() {
        let row = braille_as_blanks(row);
        if row.starts_with([' ', '\u{a0}']) || normalized_row(&row).is_empty() {
            continue;
        }
        if codex_waiting_input(&row) {
            waiting = true;
            continue;
        }
        head = Some(normalized_row(&row).into_owned());
        break;
    }
    match head {
        Some(head) if codex_status(&head) => Some(FrameReading {
            state: HarnessState::Busy,
            current: Some(head),
        }),
        Some(head) if codex_status_doubt(&head) => None,
        _ if waiting => None,
        _ => Some(FrameReading {
            state: HarnessState::Idle,
            current: nearest.map(str::to_owned),
        }),
    }
}

/// The two headings codex draws over input that waits for the running turn.
fn codex_waiting_input(row: &str) -> bool {
    row.starts_with("• Queued follow-up inputs") || row.starts_with("• Messages to be submitted")
}

/// A running turn's status row: an optional bullet, a header codex words freely,
/// then `(<elapsed> • <key> to interrupt)`, with nothing or ` · …` after it.
fn codex_status(row: &str) -> bool {
    let Some((head, tail)) = row.split_once(" to interrupt)") else {
        return false;
    };
    let Some((lead, key)) = head.rsplit_once(" • ") else {
        return false;
    };
    (tail.is_empty() || tail.starts_with(" · "))
        && !key.is_empty()
        && lead
            .rsplit_once('(')
            .is_some_and(|(_, elapsed)| codex_elapsed(elapsed))
}

/// A status row that proves no turn and no rest: drawn with the blink-off
/// bullet, cut by a narrow pane, or without its interrupt hint. A cut row counts
/// with or without a bullet, which codex omits under reduced motion.
fn codex_status_doubt(row: &str) -> bool {
    row.starts_with("◦ ")
        || row.ends_with('…')
        || row.split('(').skip(1).any(|rest| {
            rest.split_once([')', '•', '…'])
                .is_some_and(|(elapsed, _)| codex_elapsed(elapsed.trim_end()))
        })
}

/// The elapsed time codex counts on its status row: `5s`, `1m 05s`,
/// `1h 02m 05s`.
fn codex_elapsed(text: &str) -> bool {
    const UNITS: [char; 3] = ['h', 'm', 's'];
    let words: Vec<&str> = text.split(' ').collect();
    UNITS.len().checked_sub(words.len()).is_some_and(|skipped| {
        words.iter().zip(&UNITS[skipped..]).all(|(word, unit)| {
            word.strip_suffix(*unit).is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
    })
}

/// A braille-pattern cell, U+2800 to U+28FF: drawn decoration on every
/// harness ae models, never typed text.
pub(crate) fn is_braille(ch: char) -> bool {
    ('\u{2800}'..='\u{28ff}').contains(&ch)
}

/// `row` with every braille cell drawn as a blank, edges kept.
fn braille_as_blanks(row: &str) -> String {
    row.chars()
        .map(|ch| if is_braille(ch) { ' ' } else { ch })
        .collect()
}

/// `row` with every braille cell drawn as a blank, edges trimmed.
fn braille_blanked(row: &str) -> String {
    normalized_row(&braille_as_blanks(row)).into_owned()
}

/// Whether `row` is the codex placeholder, cell for cell, where a braille cell
/// may stand in for any placeholder cell but the `›` (the letter shimmer), and
/// anything after it is braille and blanks.
fn codex_placeholder(row: &str) -> bool {
    let mut cells = row.chars();
    CODEX_PLACEHOLDER.chars().enumerate().all(|(at, expected)| {
        cells
            .next()
            .is_some_and(|cell| cell == expected || (at > 0 && is_braille(cell)))
    }) && crate::deliver::region::is_furniture(cells.as_str())
}

fn codex_modal(line: &str) -> bool {
    line.contains("Press enter to confirm")
        || line.contains("press enter to confirm")
        || line.contains("esc to cancel")
        || line.contains("trust this")
}

/// `row` without the blanks a capture pads it with; its leading blanks stay.
fn drawn(row: &str) -> &str {
    row.trim_end_matches([' ', '\t', '\r', '\u{a0}'])
}

/// Whether the physical row `row` is the session title Claude Code 2.1.353 draws
/// into the upper rule of the box whose lower rule is `lower` (fixtures
/// `unknownframe/`): `──── title ─`, or ` title cut… ─` on a pane narrower than
/// the title, always exactly as wide as `lower`. Ask only the row directly above
/// the current prompt: anywhere else the same row is transcript.
pub(crate) fn claude_title_rule(row: &str, lower: &str) -> bool {
    let (row, lower) = (drawn(row), drawn(lower));
    let shaped = title_tail(row) && (row.starts_with('─') || row.ends_with("… ─"));
    shaped
        && !row.starts_with("─── ↑")
        && !row.starts_with("─── ↓")
        && claude_border(lower)
        && terminal_cells(row) == terminal_cells(lower)
}

/// The text of the physical row `row` when it is drawn into the right-aligned
/// slot of the box whose lower rule is `lower`: a blank before it, and its last
/// cell two cells before the rule's end. Claude draws its auto-compact counter
/// and its `/clear` hint there (fixtures `unknownframe/` and `clearhint/`).
fn claude_slot_text<'a>(row: &'a str, lower: &str) -> Option<&'a str> {
    let row = drawn(row);
    let text = row.trim_start_matches(' ');
    (text.len() < row.len() && terminal_cells(row) + 2 == terminal_cells(drawn(lower)))
        .then_some(text)
}

/// A native reading. Claude counts down to compaction, Codex counts context used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContextCounter {
    Next,
    Until(u8),
    Used(u8),
}

impl ContextCounter {
    /// A change of tool between capture and listing invalidates the reading.
    pub(crate) fn supports(self, tool: ToolKind) -> bool {
        let expected = match self {
            Self::Next | Self::Until(_) => IdentitySpec::BorderComposer,
            Self::Used(_) => IdentitySpec::StyleFooter,
        };
        tool.adapter().identity == expected
    }

    pub(crate) fn from_cell(cell: &str) -> Option<Self> {
        if cell == "next" {
            Some(Self::Next)
        } else if let Some(text) = cell.strip_prefix('u') {
            percentage(text).map(Self::Used)
        } else {
            percentage(cell).map(Self::Until)
        }
    }

    pub(crate) fn cell(self) -> String {
        match self {
            Self::Next => "next".to_owned(),
            Self::Until(left) => left.to_string(),
            Self::Used(used) => format!("u{used}"),
        }
    }
}

fn percentage(text: &str) -> Option<u8> {
    let value = canonical_decimal(text).filter(|value| *value <= 100)?;
    u8::try_from(value).ok()
}

/// Whether the physical row `row` is Claude's auto-compact counter at the box
/// whose lower rule is `lower`: the exact text, ending two cells before the rule.
fn claude_counter(row: &str, lower: &str) -> bool {
    counter_in_slot(row, lower).is_some()
}

fn counter_in_slot(row: &str, lower: &str) -> Option<ContextCounter> {
    match claude_slot_text(row, lower)? {
        "auto-compact next" => Some(ContextCounter::Next),
        text => percentage(text.strip_suffix("% until auto-compact")?).map(ContextCounter::Until),
    }
}

/// Whether the physical row `row` is the hint Claude Code 2.1.354 draws at a long
/// conversation, `new task? /clear to save <count> tokens`, at the box whose
/// lower rule is `lower`: the exact words, a count ([`claude_token_count`]), in
/// the slot of the counter. Measured as the last row under the mode row (classic
/// renderer) and directly above the upper rule (fullscreen renderer, fixtures
/// `clearhint/`); [`claude_rows`] asks no other place.
fn claude_clear_hint(row: &str, lower: &str) -> bool {
    claude_slot_text(row, lower)
        .and_then(|text| text.strip_prefix("new task? /clear to save "))
        .and_then(|rest| rest.strip_suffix(" tokens"))
        .is_some_and(claude_token_count)
}

/// The count of the `/clear` hint: one to three digits without a leading zero,
/// then a `k` or `M` that may follow one decimal digit (measured `173.4k`). A
/// decimal digit needs its suffix.
fn claude_token_count(text: &str) -> bool {
    let (number, suffixed) = match text.strip_suffix(['k', 'M']) {
        Some(number) => (number, true),
        None => (text, false),
    };
    let (whole, fraction) = number
        .split_once('.')
        .map_or((number, None), |(whole, digit)| (whole, Some(digit)));
    canonical_decimal(whole).is_some_and(|whole| whole <= 999)
        && fraction.is_none_or(|digit| suffixed && matches!(digit.as_bytes(), [b'0'..=b'9']))
}

/// The physical rows of `capture` with the measured furniture of the current
/// Claude box read as the plain box every grammar here knows: a title rule
/// ([`claude_title_rule`]) becomes the plain rule, and the one counter
/// ([`claude_counter`]) or `/clear` hint ([`claude_clear_hint`]), directly above
/// that rule or last under the mode row, a blank. With one in both places neither
/// is read. Every other row stays, so what proves a state is still the row that
/// proved it before.
pub(crate) fn claude_rows(capture: &str) -> Vec<&str> {
    let mut rows: Vec<&str> = capture.lines().collect();
    let _ = claude_furniture(&mut rows, false);
    rows
}

/// Stock Claude also draws notices in the counter slot and allows a
/// personal status line that begins with the prompt glyph.
fn claude_stock_rows(capture: &str) -> Vec<&str> {
    let mut rows: Vec<_> = capture.lines().collect();
    let _ = claude_furniture(&mut rows, true);
    rows
}

/// Claude's output above the live box, even while the user types. A draft
/// and a personal status line can both quote a whole error message.
pub(crate) fn claude_transcript(capture: &str) -> Option<Vec<&str>> {
    let mut rows = claude_stock_rows(capture);
    let (prompt, _) = claude_box(&rows)?;
    // Drop the same notices and blank rows as the turn reader.
    rows.truncate(claude_output(&rows[..prompt - 1]).len());
    Some(rows)
}

/// Display only, including a busy box or a draft. The seat's tool selects
/// the grammar, so a quoted Claude box in another tool cannot supply a value.
pub(crate) fn context_counter(capture: &str, tool: ToolKind) -> Option<ContextCounter> {
    match tool.adapter().identity {
        IdentitySpec::BorderComposer if capture.contains("auto-compact") => {
            claude_furniture(&mut capture.lines().collect::<Vec<_>>(), true)
        }
        IdentitySpec::StyleFooter if capture.contains("Context") => {
            codex_usage(capture).map(ContextCounter::Used)
        }
        _ => None,
    }
}

/// Read only the main composer's status line. The narrow side chat can
/// lose even its final `Agent` label to clipping, but keeps its tab bar.
/// The split view projects the main column before we look for the box.
fn codex_usage(capture: &str) -> Option<u8> {
    let main = main_thread(capture);
    if main.lines().any(sidesplit::tabs) {
        return None;
    }
    if let Some(frame) = codex_ruled(&main) {
        if !frame.contiguous {
            return None;
        }
        // A draft can leave four status rows before the hint.
        let mut rows = frame.footer.iter().take(4);
        let mut previous = rows.next()?.as_str();
        let mut status = previous.to_owned();
        for row in rows {
            if codex_labelled(row)
                || row.trim_start().starts_with("? / ")
                || !codex_wraps(previous, row, frame.width)
            {
                break;
            }
            status.push(' ');
            status.push_str(row.trim_start());
            previous = row;
        }
        return codex_usage_items(&status);
    }
    // With no rules, only the placeholder and the measured bottom geometry
    // prove the footer. Early releases drew a single row without a hint.
    if let Some((footer, _)) = codex_hinted_rows(&main) {
        let status = footer
            .iter()
            .map(|row| row.trim_start())
            .collect::<Vec<_>>()
            .join(" ");
        return codex_usage_items(&status);
    }
    let frame = codex_frame(&main)?;
    if !codex_placeholder(&frame.prompt)
        || frame.above.as_deref().is_some_and(codex_modal)
        || !codex_footer(&frame.footer)
    {
        return None;
    }
    codex_usage_items(&frame.footer)
}

/// Only whole cells count. A title can quote an item, so all readings
/// have to agree. A cut after a separator leaves the preceding item whole.
fn codex_usage_items(status: &str) -> Option<u8> {
    let (_, _, items) = codex_footer_parts(status)?;
    let mut reading = None;
    for cell in items.strip_suffix(" ·…").unwrap_or(items).split(" · ") {
        if let Some(text) = cell.strip_prefix("Context ")
            && text.contains(['%', '…'])
        {
            let (number, unit) = text.split_once("% ")?;
            let value = percentage(number)?;
            let used = match unit {
                "used" => value,
                "left" => 100 - value,
                _ => return None,
            };
            if reading.replace(used).is_some_and(|prior| prior != used) {
                return None;
            }
        }
    }
    reading
}

/// Normalize the box and return the counter before its row becomes a blank.
/// The stock reader admits a personal status line that can itself start
/// with ❯. Read its prompt above the closing rule. The other readers,
/// including Muse, keep their original prompt and slot grammar.
fn claude_furniture(rows: &mut [&str], stock: bool) -> Option<ContextCounter> {
    let prompt = if stock {
        let end = rows.iter().rposition(|row| claude_border(drawn(row)))?;
        claude_prompt(&rows[..end])?
    } else {
        claude_prompt(rows)?
    };
    let lower = rows[prompt + 1..]
        .iter()
        .copied()
        .find(|row| claude_border(drawn(row)))?;
    let top = prompt.checked_sub(1)?;
    if claude_title_rule(rows[top], lower) {
        rows[top] = lower;
    }
    let furniture = |at: usize| {
        claude_counter(rows[at], lower)
            || claude_clear_hint(rows[at], lower)
            || (stock && claude_box_notice(rows[at], lower))
    };
    let above = top
        .checked_sub(1)
        .filter(|&at| claude_border(drawn(rows[top])) && furniture(at));
    let mode = |row: &str| {
        if stock {
            claude_mode(row.trim())
        } else {
            normalized_row(row).starts_with('⏵')
        }
    };
    let below = rows
        .iter()
        .rposition(|row| !normalized_row(row).is_empty())
        .filter(|&at| at > prompt && furniture(at) && mode(rows[at - 1]));
    if let (Some(at), None) | (None, Some(at)) = (above, below) {
        let counter = counter_in_slot(rows[at], lower);
        rows[at] = "";
        if claude_border(drawn(rows[top])) {
            return counter;
        }
    }
    None
}

pub(crate) const CLAUDE_INSERT: &str = "-- INSERT -- ";
const BYPASS: &str = "⏵⏵ bypass permissions on";
const CUT_BYPASS: &str = "⏵⏵ bypass permissions";

/// The mode is the first cell of the last row, below any personal status
/// lines. An arrow alone can be part of a status line.
pub(crate) fn claude_mode(row: &str) -> bool {
    // At 40 columns the INSERT sign displaces the last word of bypass.
    let row = match row.strip_prefix(CLAUDE_INSERT) {
        Some(CUT_BYPASS) => return true,
        Some(mode) => mode,
        None => row,
    };
    [
        BYPASS,
        "⏵⏵ accept edits on",
        "⏵⏵ auto mode on",
        "⏵⏵ don't ask on",
        "⏸ manual mode on",
        "⏸ plan mode on",
    ]
    .iter()
    .any(|&mode| {
        row.strip_prefix(mode).is_some_and(|tail| {
            tail.is_empty()
                || tail.starts_with(" (")
                || tail.starts_with(" ·")
                || tail.starts_with("  ")
        })
    })
}

/// Claude Code 2.1.358 cuts the interrupt cell to `esc to i…` at 40 columns.
fn interrupt_offered(mode: &str) -> bool {
    let offer = "esc to interrupt";
    mode.split(" · ").skip(1).map(str::trim_start).any(|cell| {
        cell.starts_with(offer)
            || cell
                .strip_suffix('…')
                .is_some_and(|part| !part.is_empty() && offer.starts_with(part))
    })
}

/// Additional occupants of the counter slot, measured in both renderers.
fn claude_box_notice(row: &str, lower: &str) -> bool {
    let Some(text) = claude_slot_text(row, lower) else {
        return false;
    };
    matches!(
        text,
        "○ low · /effort"
            | "◐ medium · /effort"
            | "● high · /effort"
            | "◉ xhigh · /effort"
            | "◈ max · /effort"
            | "ctrl+y to paste deleted text"
    ) || count_of(text) == Some("tokens")
}

/// The same physical boundaries for activity, drafts, dictation, limits and login.
/// Keep row numbers intact for the styled reads. Only Claude draws
/// this frame. Muse shares the input model but keeps its original grammar.
pub(crate) struct ClaudePane<'a> {
    rows: Vec<&'a str>,
    pub(crate) prompt: usize,
    lower: usize,
    mode: usize,
}

impl<'a> ClaudePane<'a> {
    pub(crate) fn read(capture: &'a str) -> Option<Self> {
        let rows = claude_stock_rows(capture);
        let (prompt, lower) = claude_box(&rows)?;
        let top = prompt.checked_sub(1)?;
        let rule = drawn(rows[lower]);
        if !claude_border(rule) || drawn(rows[top]) != rule {
            return None;
        }
        let mode = rows.iter().rposition(|row| !drawn(row).is_empty())?;
        (mode > lower && claude_mode(rows[mode].trim())).then_some(Self {
            rows,
            prompt,
            lower,
            mode,
        })
    }

    fn mode(&self) -> &str {
        self.rows[self.mode].trim()
    }

    /// Only a whole, single-row prompt can prove an empty box or a draft.
    pub(crate) fn input(&self) -> Option<&str> {
        (self.prompt + 1 == self.lower).then(|| drawn(self.rows[self.prompt]))
    }

    /// Transcript through the last output, before notices at the box.
    pub(crate) fn output(&self) -> &[&str] {
        claude_output(&self.rows[..self.prompt - 1])
    }

    pub(crate) fn interruptible(&self) -> bool {
        interrupt_offered(self.mode())
    }
}

/// Whether the mode row under the box of `rows` offers to interrupt a turn.
fn claude_interruptible(rows: &[&str]) -> bool {
    let prompt = rows
        .iter()
        .rposition(|row| normalized_row(row).starts_with('❯'));
    rows[prompt.unwrap_or(rows.len())..]
        .iter()
        .any(|row| normalized_row(row).starts_with('⏵') && row.contains("esc to interrupt"))
}

/// Whether only [`claude_rows`] admits the box of `capture` while its mode row
/// offers to interrupt a turn. No proof of rest may stand on such a frame, so
/// the limit reader refuses it. A draft, a recording, the armed
/// resume and a spinner are observations and still read.
pub(crate) fn claude_rest_refused(capture: &str) -> bool {
    let rows = claude_rows(capture);
    claude_interruptible(&rows) && !rows.iter().copied().eq(capture.lines())
}

/// [`clean_lines`] of [`claude_rows`].
fn claude_lines(capture: &str) -> Vec<Cow<'_, str>> {
    claude_rows(capture)
        .into_iter()
        .map(normalized_row)
        .filter(|line| !line.is_empty())
        .collect()
}

/// The notice Claude Code 2.1.353 leaves after it compacted a seat at rest.
const CLAUDE_IDLE_COMPACTED: &str = "∷ Compacted while idle, before the prompt cache expired · \
     turn off with \"idleCompaction\": false in settings.json";

/// The head and the joints of the notice Claude Code 2.1.358 leaves when it
/// copied the conversation to another login (fixtures `claude-copy-session/`).
const CLAUDE_COPIED: &str = "∷ Copied to ";
const CLAUDE_ORIGINAL: &str = ". The original stays with ";
const CLAUDE_STARTER: &str = "the account that started it";

/// Whether the newest output over the empty box of `rows` is one whole notice
/// of rest, [`CLAUDE_IDLE_COMPACTED`] or the copy notice ([`claude_copy_notice`]),
/// its head at the first column and its wrapped rows indented by two, while the
/// mode row names no running turn.
fn claude_rest_notice(rows: &[&str]) -> bool {
    let Some(prompt) = rows.iter().rposition(|row| normalized_row(row) == "❯") else {
        return false;
    };
    let above = &rows[..prompt.saturating_sub(1)];
    let inked = |row: &&str| !normalized_row(row).is_empty();
    let (Some(head), Some(last)) = (
        above.iter().rposition(|row| row.starts_with("∷ ")),
        above.iter().rposition(inked),
    ) else {
        return false;
    };
    let notice = &above[head..=last];
    let text: Vec<_> = notice.iter().map(|row| normalized_row(row)).collect();
    let text = text.join(" ");
    (text == CLAUDE_IDLE_COMPACTED || claude_copy_notice(&text))
        && notice[1..].iter().all(|row| {
            row.strip_prefix("  ")
                .is_some_and(|text| !text.starts_with(char::is_whitespace))
        })
        && !claude_interruptible(rows)
}

/// Whether `text` is the whole copy notice: the copy's login, then the login
/// the original stays with or the words for the account that started it, and
/// nothing before, between or behind.
fn claude_copy_notice(text: &str) -> bool {
    text.strip_prefix(CLAUDE_COPIED)
        .and_then(|rest| rest.strip_suffix('.'))
        .and_then(|rest| rest.split_once(CLAUDE_ORIGINAL))
        .is_some_and(|(copy, original)| {
            claude_login(copy) && (original == CLAUDE_STARTER || claude_login(original))
        })
}

/// Whether `cell` is one address, optionally followed by one organization in
/// brackets, as the copy notice draws a login.
fn claude_login(cell: &str) -> bool {
    cell.split_once(" (")
        .map_or(claude_address(cell), |(address, organization)| {
            claude_address(address)
                && organization
                    .strip_suffix(')')
                    .is_some_and(|name| !name.trim().is_empty() && !name.contains(['(', ')']))
        })
}

/// Whether `cell` is one address: one `@` between non-empty parts, no blank.
pub(crate) fn claude_address(cell: &str) -> bool {
    !cell.contains(char::is_whitespace)
        && cell.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

/// Muse still uses the original bordered input grammar.
fn read_muse(capture: &str) -> Option<FrameReading> {
    let lines = claude_lines(capture);
    let prompt_index = lines.iter().rposition(|line| *line == "❯")?;
    if !claude_input_frame(&lines, prompt_index) {
        return None;
    }
    let current = lines[..prompt_index]
        .iter()
        .rev()
        .find(|line| !claude_chrome(line));
    let state = match current {
        Some(line) if claude_spinner(line) => HarnessState::Busy,
        _ if claude_rest_refused(capture) => return None,
        Some(line) if claude_done(line) => HarnessState::Idle,
        Some(line) if claude_compacted(line) => HarnessState::Idle,
        None => HarnessState::Idle,
        _ if claude_rest_notice(&claude_rows(capture)) => HarnessState::Idle,
        _ if claude_restored(&claude_rows(capture)) => HarnessState::Idle,
        _ => HarnessState::Unknown,
    };
    Some(FrameReading {
        state,
        current: current.map(ToString::to_string),
    })
}

/// A hold dictation starts from the same frame the watchdog reads.
#[must_use]
pub fn dictation_start_state(capture: &str, tool: ToolKind) -> HarnessState {
    classify(capture, tool)
}

fn read_claude(capture: &str) -> Option<FrameReading> {
    let pane = ClaudePane::read(capture)?;
    if pane.input()? != "❯" {
        return None;
    }
    let above = &pane.rows[..pane.prompt - 1];
    let output = pane.output();
    let spinner = claude_turn(output);
    let current = spinner
        .or_else(|| output.last().copied())
        .map(|line| normalized_row(line).into_owned());
    let state = if spinner.is_some() {
        HarnessState::Busy
    } else if pane.interruptible() {
        return None;
    } else if above.iter().all(|row| drawn(row).is_empty())
        || claude_finished(output)
        || claude_end_notice(output, pane.rows[pane.lower])
        || current.as_deref().is_some_and(claude_compacted)
        || claude_banner(output)
        || (claude_folded(output) || claude_cut_command(output))
            && !claude_offer_named(&pane.rows[pane.lower + 1..])
        || claude_rest_notice(&pane.rows[..=pane.prompt])
        || claude_restored(&pane.rows[..=pane.prompt])
    {
        HarnessState::Idle
    } else {
        HarnessState::Unknown
    };
    Some(FrameReading { state, current })
}

/// Display only, on an otherwise active seat with an unknown frame. A
/// person can still be typing, or the turn can still be running, without
/// the complete frame we would need to start the idle clock.
pub(crate) fn unread_claude(capture: &str, tool: ToolKind) -> bool {
    if tool.adapter().identity != IdentitySpec::BorderComposer {
        return false;
    }
    let rows = claude_stock_rows(capture);
    let Some((prompt, lower)) = claude_box(&rows) else {
        // Shell mode replaces both the prompt and the mode row while typing.
        return claude_box_with_marker(&rows, '!')
            .and_then(|(_, lower)| rows.get(lower + 1))
            .is_none_or(|row| row.trim() != "! for shell mode");
    };
    // Include a draft that wraps, starts on its second row or has scrolled.
    let Some((first, rest)) = rows[prompt..lower].split_first() else {
        return true;
    };
    if (drawn(first) != "❯" && !claude_failure_hint_row(first))
        || rest.iter().any(|row| !drawn(row).is_empty())
    {
        return false;
    }
    let footer: Vec<_> = rows[lower + 1..].iter().map(|row| row.trim()).collect();
    let mode = footer.iter().rposition(|row| claude_mode(row));
    if claude_agents(&footer[mode.map_or(0, |at| at + 1)..])
        || mode.is_some_and(|at| {
            let row = footer[at];
            interrupt_offered(row) || claude_count_cell(row).is_some() || claude_count_cut(row)
        })
    {
        return false;
    }
    let output = claude_output(&rows[..prompt - 1]);
    claude_turn(output).is_none() && !compaction_bar(output)
}

/// Older releases show the progress of /compact on the next row.
fn compaction_bar(rows: &[&str]) -> bool {
    let [.., action, bar] = rows else {
        return false;
    };
    drawn(action).ends_with(" Compacting conversation…")
        && bar.trim().starts_with(['▰', '▱'])
        && drawn(bar).ends_with('%')
}

/// Stop at the nearest output behind the measured notices. Keep the
/// physical indents and gaps of the other blocks.
fn claude_output<'a>(mut rows: &'a [&'a str]) -> &'a [&'a str] {
    while let Some(last) = rows.iter().rposition(|row| !drawn(row).is_empty()) {
        rows = &rows[..=last];
        let notice = (last.saturating_sub(3)..=last).rev().find(|&start| {
            let text: Vec<_> = rows[start..]
                .iter()
                .map(|row| normalized_row(row))
                .collect();
            claude_startup_notice(&text.join(" "))
        });
        if let Some(start) = notice {
            rows = &rows[..start];
            continue;
        }
        return rows;
    }
    &[]
}

fn spinner_time(row: &str) -> bool {
    row.split_once("… (").is_some_and(|(_, tail)| {
        tail.split_once(['·', ')'])
            .is_some_and(|(elapsed, _)| codex_elapsed(elapsed.trim_end()))
    })
}

/// Claude indents tips, task lists and quoted text by at least two cells.
/// A wrapped task name or hook message starts in column zero or one.
fn live_row(row: &str) -> bool {
    !drawn(row).is_empty()
        && !row
            .strip_prefix([' ', '\u{a0}'])
            .is_some_and(|rest| rest.starts_with([' ', '\u{a0}']))
}

/// Text hides the interrupt offer. Read the nearest live row above the
/// box, including a task name split at any letter or even after the glyph.
fn claude_live(rows: &[&str]) -> bool {
    let Some(last) = rows.iter().rposition(|row| live_row(row)) else {
        return false;
    };
    let end = drawn(rows[last]);
    let below = &rows[last + 1..];
    // A connection error can end in "(ENOTFOUND)" with the entire
    // retry on the next row. Check it before looking for a spinner.
    if claude_retry(end, below) {
        return true;
    }
    if !end.ends_with(['…', ')']) || end.ends_with(" · retrying…") {
        return false;
    }

    let mut bracket = false;
    let mut opens_below = false;
    for (offset, row) in rows[..=last].iter().rev().enumerate() {
        let line = drawn(row);
        if offset > 0 && (!live_row(line) || line.ends_with(')')) {
            break;
        }
        // A full row pushes the opening bracket of a hook to the next row.
        bracket |= line.contains("… (") || (line.ends_with('…') && opens_below);
        opens_below = line.trim_start().starts_with('(');
        let (sign, words) = line.split_once(' ').unwrap_or((line, ""));
        if !matches!(sign, "✻" | "✽" | "✶" | "✳" | "✢" | "·" | "●")
            || words.starts_with(char::is_whitespace)
        {
            continue;
        }
        if (end.ends_with(')') && !bracket) || (offset == 0 && words.starts_with('…')) {
            return false;
        }
        // Outside macOS a reply can start with the reduced-motion dot.
        // Its continuation is indented. A task list sits under a long name.
        return sign != "●"
            || offset > 0
            || spinner_time(words)
            || words.strip_suffix('…').is_some_and(|name| {
                !name.contains(char::is_whitespace)
                    || below.first().is_some_and(|row| row.starts_with("  ⎿"))
            });
    }
    false
}

/// The wait between API attempts replaces the spinner. Only consecutive
/// wraps indented by two spaces belong to the attempt, up to the next tip.
fn claude_retry(row: &str, below: &[&str]) -> bool {
    let Some(head) = row.strip_prefix("✻ ") else {
        return false;
    };
    let mut text = Cow::Borrowed(head);
    for row in below {
        let Some(part) = drawn(row)
            .strip_prefix("  ")
            .filter(|part| !part.starts_with('⎿') && !part.starts_with(char::is_whitespace))
        else {
            break;
        };
        let joined = text.to_mut();
        joined.push(' ');
        joined.push_str(part);
    }
    let Some((cause, retry)) = text.rsplit_once(" · retrying") else {
        return false;
    };
    let Some((wait, attempt)) = retry.split_once(" · attempt ") else {
        return false;
    };
    let Some((step, total)) = attempt.split_once('/') else {
        return false;
    };
    !cause.is_empty()
        && !cause.starts_with(char::is_whitespace)
        && (wait == "…" || wait.strip_prefix(" in ").is_some_and(codex_elapsed))
        && [step, total]
            .iter()
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Only a spinner may own a trailing tip. The status in parentheses can
/// include a hook message over several rows. Its first closing row ends it.
fn claude_turn<'a>(rows: &[&'a str]) -> Option<&'a str> {
    let mut end = rows.len().checked_sub(1)?;
    let mut tip = end;
    while tip > 0
        && rows[tip]
            .strip_prefix("     ")
            .is_some_and(|part| part.starts_with(|c: char| !c.is_whitespace()))
    {
        tip -= 1;
    }
    if rows[tip].starts_with("  ⎿") && normalized_row(rows[tip]).starts_with("⎿  Tip:") {
        end = tip.checked_sub(1)?;
    }
    let last = drawn(rows[end]);
    if last.ends_with(')') {
        for (offset, &row) in rows[..=end].iter().rev().enumerate() {
            let row = drawn(row);
            if row.is_empty() || (offset > 0 && row.ends_with(')')) {
                break;
            }
            if claude_spinner(row.trim_start()) {
                return Some(row);
            }
        }
        return None;
    }
    // Before the counter, Claude draws only the glyph and a verb.
    let word = last
        .strip_prefix(['✻', '✽', '✶', '✳', '✢', '·'])?
        .strip_prefix(' ')?
        .strip_suffix('…')?;
    (!word.is_empty() && !word.starts_with("Compacting") && !word.contains('…')).then_some(last)
}

/// After text the interruption wraps. After a tool it ends at the edge
/// of the pane. A running tool at the moment of Esc can already have an
/// empty box and no spinner, so only the end notice itself proves rest.
fn claude_end_notice(rows: &[&str], rule: &str) -> bool {
    const STOP: &str = "Interrupted · What should Claude do instead?";
    let Some((last, before)) = rows.split_last() else {
        return false;
    };
    let line = drawn(last).replace('\u{a0}', " ");
    let previous = || before.last().map(|row| drawn(row).replace('\u{a0}', " "));
    match line.as_str() {
        "  instead?" => previous().as_deref() == Some("∷ Interrupted · What should Claude do"),
        "     summary)" => previous().as_deref() == Some("  ⎿  Compacted (ctrl+o to see full"),
        _ if line.strip_prefix("∷ ") == Some(STOP) => true,
        _ => line.strip_prefix("  ⎿  ").is_some_and(|message| {
            message == STOP
                || message.strip_suffix('…').is_some_and(|head| {
                    head.starts_with("Interrupted · ")
                        && head.len() < STOP.len()
                        && STOP.starts_with(head)
                        && terminal_cells(&line) == terminal_cells(drawn(rule))
                })
        }),
    }
}

/// A continuation must complete the clock or the background job count,
/// with exactly two leading spaces and no intervening blank row.
fn claude_finished(rows: &[&str]) -> bool {
    let Some((last, before)) = rows.split_last() else {
        return false;
    };
    if claude_done(last.trim_start()) {
        return true;
    }
    let Some(part) = drawn(last).strip_prefix("  ") else {
        return false;
    };
    let Some(head) = before.last().filter(|row| row.starts_with("✻ ")) else {
        return false;
    };
    if part.is_empty() || part.starts_with(char::is_whitespace) {
        return false;
    }
    let line = format!("{} {part}", drawn(head));
    let Some((_, tail)) = line.split_once(" · done ") else {
        return false;
    };
    let time = if let Some((time, running)) = tail.split_once(" · ") {
        let Some(counts) = running.strip_suffix(" still running") else {
            return false;
        };
        if !counts.split(", ").all(|count| {
            matches!(
                count_of(count),
                Some("shell" | "shells" | "monitor" | "monitors")
            )
        }) {
            return false;
        }
        time
    } else {
        tail
    };
    let Some((clock, "AM" | "PM")) = time.rsplit_once(' ') else {
        return false;
    };
    let clock = match clock.split_once(' ') {
        Some((day, clock)) if day.ends_with("day") => clock,
        _ => clock,
    };
    clock.split_once(':').is_some_and(|(hour, minute)| {
        (1..=2).contains(&hour.len())
            && minute.len() == 2
            && hour
                .bytes()
                .chain(minute.bytes())
                .all(|b| b.is_ascii_digit())
    })
}

/// On a narrow pane the version moves to its own row above the logo.
/// History above a complete banner can still show the preceding dialog.
fn claude_banner(rows: &[&str]) -> bool {
    let [older @ .., name, model, place] = rows else {
        return false;
    };
    let Some(first) = name.trim().strip_prefix("▐▛███▛█   ") else {
        return false;
    };
    let version = |text: &str| {
        text.strip_prefix("Claude Code v")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    };
    (version(first) || older.last().is_some_and(|row| version(row.trim())))
        && model.trim().starts_with("▝▜██████▀  ")
        && place.trim().starts_with("▝▝   ▝▝   ")
}

/// Measured notices after a banner or turn, including the update notice on
/// resume. The effort notice needs the geometry of the counter slot.
fn claude_startup_notice(line: &str) -> bool {
    /// `text` as a run of ASCII digits, then `rest`.
    fn counted<'a>(text: &'a str, rest: &str) -> Option<&'a str> {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0)
            .then(|| text.get(digits..)?.strip_prefix(rest))
            .flatten()
    }
    let login = line
        .strip_prefix("⚠ Your login expires in ")
        .and_then(|rest| counted(rest, " days · run /login to renew"))
        .is_some_and(str::is_empty);
    let weekly = line
        .strip_prefix("You've used ")
        .and_then(|rest| counted(rest, "% of your weekly limit · resets "))
        .and_then(|rest| rest.split_once(" · try /model "))
        .and_then(|(when, rest)| Some((when, rest.strip_suffix(" · more runway")?)))
        .is_some_and(|(when, model)| {
            !when.is_empty()
                && !when.contains(" · ")
                && !model.is_empty()
                && model
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.')
        });
    line == "✔ Update installed · Restart to update"
        || line == "✉ You've got mail · a letter from the Claude Code team · /letter to open"
        || login
        || weekly
}

fn claude_input_frame(lines: &[Cow<'_, str>], prompt_index: usize) -> bool {
    let Some(before) = prompt_index
        .checked_sub(1)
        .and_then(|index| lines.get(index))
    else {
        return false;
    };
    let after = &lines[prompt_index + 1..];
    claude_border(before)
        && after.first().is_some_and(|line| claude_border(line))
        && after
            .iter()
            .all(|line| claude_chrome(line) || claude_limit_footer(line))
        && after.iter().any(|line| line.starts_with('🧠'))
        && after.iter().any(|line| line.starts_with('⏵'))
}

/// Whether `line` is claude's running-turn row — read by the usage-limit
/// menu's stop proof (`watchdog::limit_menu_idle`) as well as the frame grammar.
pub(crate) fn claude_spinner(line: &str) -> bool {
    let mut chars = line.chars();
    matches!(chars.next(), Some('✻' | '✽' | '✶' | '✳' | '✢' | '·'))
        && chars.as_str().contains("… (")
}

/// Whether `line` is claude's finished-turn row — read by the limit stop proof
/// (`watchdog::limit_standing`) as settled output as well as the frame grammar.
pub(crate) fn claude_done(line: &str) -> bool {
    line.starts_with("✻ ") && line.contains(" · done ")
}

/// The row Claude Code draws above the box after `/compact`, matched exactly: it
/// reads the frame as ready, never as proof that compaction happened.
fn claude_compacted(line: &str) -> bool {
    line == "⎿  Compacted (ctrl+o to see full summary)"
}

/// Whether the newest output is one of the two folded tool results. A resumed
/// conversation whose turn was cut ends on it, with no done row. A line count
/// closes a tool result, under its `⎿` row: a command that prints it reads
/// alike. A read count follows the message rows with no blank row between.
/// Accepted limit: a typed message that ends in exactly that row reads idle.
fn claude_folded(rows: &[&str]) -> bool {
    let Some((last, above)) = rows.split_last() else {
        return false;
    };
    let Some(row) = drawn(last).strip_suffix(" (ctrl+o to expand)") else {
        return false;
    };
    let count = |n: &str| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit());
    let lines = row.strip_prefix("     … +");
    if let Some(n) = lines.and_then(|rest| rest.strip_suffix(" lines")) {
        let mut upward = above.iter().rev().map(|row| drawn(row));
        let head = upward.find(|row| !row.is_empty() && !row.starts_with("     "));
        return count(n) && head.is_some_and(|row| row.starts_with("  ⎿"));
    }
    row.strip_prefix("  Read ")
        .and_then(|read| {
            read.strip_suffix(" file")
                .or_else(|| read.strip_suffix(" files"))
        })
        .is_some_and(count)
}

/// A resumed cut command ends on one summary row or on its whole `Bash` block.
fn claude_cut_command(rows: &[&str]) -> bool {
    const NOTICE: &str = "This command was cut off: it was killed while Claude Code was shutting \
        down, so any exit code comes from the kill, not from the command. It will not be rerun \
        automatically and may be half done. Check what it completed before you continue or rerun \
        it. If it could have brought the machine down, for example by using too much memory, do \
        the work another way.";
    let many = |n: &str| canonical_decimal(n).is_some_and(|n| n > 1);
    let summary = |row: &str| {
        let ran = row.strip_prefix("  Ran ").unwrap_or_default();
        let plural = ran.strip_suffix(" shell commands · 1 failed");
        ran == "1 shell command · 1 failed" || plural.is_some_and(many)
    };
    if matches!(rows, [.., gap, last] if drawn(gap).is_empty() && summary(drawn(last))) {
        return true;
    }
    let Some(head) = rows.iter().rposition(|row| drawn(row).starts_with("  ⎿")) else {
        return false;
    };
    let tool = rows[..head].iter().rfind(|row| !row.starts_with("     "));
    let name = tool.and_then(|row| row.strip_prefix(['⏺', '●']));
    // Only the client's own elbow: a command that prints the block draws a second one.
    let code = drawn(rows[head]).strip_prefix("  ⎿ \u{a0}Error: Exit code ");
    let rest = rows[head + 1..].join(" ");
    name.is_some_and(|name| name.starts_with(" Bash("))
        && matches!(code.and_then(canonical_decimal), Some(0..=255))
        && rest.split_whitespace().eq(NOTICE.split_whitespace())
}

/// Whether the newest output over the empty box of `rows` is the whole block
/// Claude Code 2.1.358 draws when `/compact` restored files or skills (fixtures
/// `claude-compactrows-*`): the exact compacted row, file rows, at most one
/// skills row, no blank row between, and a mode row that names no running turn.
/// A wrapped part is indented by five and counts only behind a file row or a
/// skills row whose bracket is still open. The limit: the same rows quoted at
/// the same indent as the newest output read alike, as [`claude_compacted`] does.
fn claude_restored(rows: &[&str]) -> bool {
    const FILE: &str = "  ⎿  Referenced file ";
    let Some(prompt) = rows.iter().rposition(|row| normalized_row(row) == "❯") else {
        return false;
    };
    // The row above the prompt is the box's own top rule.
    let above = rows[..prompt.saturating_sub(1)]
        .join("\n")
        .replace('\u{a0}', " ");
    let above: Vec<&str> = above.trim_end().lines().map(str::trim_end).collect();
    let compacted = |row: &&str| row.strip_prefix("  ").is_some_and(claude_compacted);
    let Some(head) = above.iter().rposition(compacted) else {
        return false;
    };
    // Each row with its wrapped parts. A part behind a closed skills row leaves
    // that bracket among the names, which refuses the block.
    let mut block: Vec<String> = Vec::new();
    for row in &above[head + 1..] {
        let part = row.strip_prefix("     ").filter(|part| {
            let ink = !part.starts_with(|c: char| c.is_whitespace() || c == '⎿');
            ink && !claude_spinner(part) && !claude_done(part)
        });
        match (part, block.last_mut()) {
            (Some(part), Some(last)) => last.push_str(part),
            _ => block.push((*row).to_owned()),
        }
    }
    let skills = |row: &String| {
        row.strip_prefix("  ⎿  Skills restored (")
            .and_then(|names| names.strip_suffix(')'))
            .is_some_and(|names| !names.trim().is_empty() && !names.contains(['(', ')']))
    };
    let files = block.len() - usize::from(block.last().is_some_and(skills));
    !block.is_empty()
        && block[..files].iter().all(|row| row.starts_with(FILE))
        && !claude_interruptible(rows)
}

pub(crate) fn claude_chrome(line: &str) -> bool {
    claude_border(line)
        || line.starts_with('🧠')
        || line.starts_with('⏵')
        || line.starts_with('✔')
        || line.starts_with("⎿  Tip:")
}

/// The two rows Claude Code 2.1.296 draws BELOW the box on a usage limit (measured):
/// footer only — above the box they are transcript and prove nothing idle.
fn claude_limit_footer(line: &str) -> bool {
    line.starts_with(CLAUDE_LIMIT_FOOTER) || line.starts_with(CLAUDE_AUTO_CONTINUE)
}

/// Whether Claude Code will continue the turn itself at the usage reset.
/// Only `Continuing automatically at …` between the empty box and the mode
/// row counts. The same words can remain in the transcript after Esc.
#[must_use]
pub fn auto_continue_armed(capture: &str, tool: ToolKind) -> bool {
    claude_live_footer(capture, tool, CLAUDE_AUTO_CONTINUE)
}

/// Whether the same live footer as [`auto_continue_armed`] shows a usage limit.
/// Claude Code 2.1.353 still draws it after the person answers the
/// `/rate-limit-options` dialog, even when the transcript has no limit row.
/// A running turn is the caller's to refuse.
#[must_use]
pub fn claude_limit_footer_live(capture: &str, tool: ToolKind) -> bool {
    claude_live_footer(capture, tool, CLAUDE_LIMIT_FOOTER)
}

fn claude_live_footer(capture: &str, tool: ToolKind, prefix: &str) -> bool {
    tool.adapter().identity == IdentitySpec::BorderComposer
        && ClaudePane::read(capture).is_some_and(|pane| {
            pane.input() == Some("❯")
                && pane.rows[pane.lower + 1..pane.mode]
                    .iter()
                    .any(|row| normalized_row(row).starts_with(prefix))
        })
}

/// The live footer's limit row, as Claude Code 2.1.296 to 2.1.353 draw it.
pub(crate) const CLAUDE_LIMIT_FOOTER: &str = "⚠ Usage limit reached";

/// The armed resume's footer row, as Claude Code 2.1.296 and 2.1.317 draw it.
const CLAUDE_AUTO_CONTINUE: &str = "Continuing automatically at ";

/// The row Claude Code 2.1.332 draws in place of its `⏵` mode row while a
/// fresh bracketed-paste chip sits in the box (measured 2026-11-27, fixture
/// `claude-voice-paste-hint-2.1.332-199x38.esc`). It is footer furniture, not a
/// voice state: a recording or transcribing frame is read before it.
const CLAUDE_PASTE_HINT: &str = "paste again to expand";

pub(crate) fn claude_border(line: &str) -> bool {
    !line.is_empty() && line.chars().all(|c| matches!(c, '─' | '━' | '═'))
}

pub(crate) fn codex_footer(line: &str) -> bool {
    let Some((model, effort, path)) = codex_footer_parts(line) else {
        return false;
    };
    // codex 0.156 capitalises the model it draws (`GPT-6-Astra`).
    model
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("gpt-"))
        && (valid_effort(effort) || effort == CODEX_PERSISTENT)
        && !path.is_empty()
}

/// The word codex 0.177.4 draws where an effort level stands while its
/// Persistent mode is on (`GPT-6.3-Astra persistent fast · ~ · …`, fixture
/// `codex-busy-persistent-fast-0.177.4-199x39.esc`). A mode, not an effort
/// level, so only the footer's SHAPE accepts it, and the footer is read as the
/// frame it is. [`valid_effort`] does not list it: the model is named, no
/// effort is, and the profile, picker and slug parsers never see the word.
/// STANDING OBLIGATION, like [`CODEX_TIERS`]: add a word only from a capture.
const CODEX_PERSISTENT: &str = "persistent";

fn current_claude_identity(capture: &str) -> HarnessIdentity {
    let lines = claude_lines(capture);
    let Some(prompt_index) = lines.iter().rposition(|line| *line == "❯") else {
        return HarnessIdentity::default();
    };
    if !claude_input_frame(&lines, prompt_index) {
        return HarnessIdentity::default();
    }
    lines[prompt_index + 1..]
        .iter()
        .rfind(|line| line.starts_with('🧠'))
        .map_or_else(HarnessIdentity::default, |line| parse_claude_identity(line))
}

fn parse_claude_identity(line: &str) -> HarnessIdentity {
    let Some(rest) = line.strip_prefix("🧠 ") else {
        return HarnessIdentity::default();
    };
    let Some((identity, _chrome)) = rest.split_once("  📁") else {
        return HarnessIdentity::default();
    };
    if let Some(model) = CLAUDE_MODELS
        .iter()
        .find(|candidate| **candidate == identity)
    {
        return HarnessIdentity {
            model: Some((*model).to_owned()),
            effort: None,
        };
    }
    // Past an exact label, only ` (<effort>)` may follow a model. Any other
    // suffix is a variant nobody measured (`(2M context)`), so it proves NO
    // model: reading its base would let a follow pin the wrong model.
    let Some((model_text, effort)) = identity.rsplit_once(" (").and_then(|(model, suffix)| {
        let effort = suffix
            .strip_suffix(')')
            .filter(|value| valid_effort(value))?;
        Some((model, effort))
    }) else {
        return HarnessIdentity::default();
    };
    let model = CLAUDE_MODELS
        .iter()
        .find(|candidate| **candidate == model_text)
        .map(|candidate| (*candidate).to_owned());
    HarnessIdentity {
        model,
        effort: Some(effort.to_owned()),
    }
}

/// The display labels claude's own footer draws. A CLOSED list, so a label that
/// is not here proves NO model: the seat's drift row is never written and the
/// manual choice is never followed. STANDING OBLIGATION, like a toolchain pin —
/// add the label when a new claude model ships, or it stays silently
/// unfollowable.
const CLAUDE_MODELS: [&str; 11] = [
    "Fable 5.1",
    "Fable 5.2",
    "Haiku 5.5",
    "Opus 4.8",
    "Opus 5 (1M context)",
    "Opus 5",
    "Opus 5.5",
    "Opus 5.5 (1M context)",
    "Opus 5.6",
    "Sonnet 5.5",
    "Sonnet 5.6",
];

/// Is this the spelling a display-label harness's own footer draws? Because the
/// list above is CLOSED, a `false` here PROVES the value was not read from such
/// a pane — which is how a follow tells a stale observation carried over from
/// another harness from one of its own.
#[must_use]
pub(crate) fn is_claude_model_label(value: &str) -> bool {
    CLAUDE_MODELS.contains(&value)
}

fn current_codex_identity(capture: &str) -> HarnessIdentity {
    codex_frame_identity(capture)
        .or_else(|| codex_wrapped_identity(capture))
        .unwrap_or_default()
}

/// The identity on the frame [`codex_frame`] cuts.
fn codex_frame_identity(capture: &str) -> Option<HarnessIdentity> {
    let frame = codex_frame(capture)?;
    (codex_placeholder(&frame.prompt)
        && codex_footer_parts(&frame.footer).is_some()
        && !frame.above.as_deref().is_some_and(codex_modal))
    .then(|| parse_codex_identity(&frame.footer))
}

/// The hint row codex 0.172 draws under its footer, indent included. A narrow pane drops the
/// shortcuts half, and only a right-aligned warning cell may follow.
const CODEX_AGENTS_HINT: &str = "  ← for agents";

/// The whole hint row of a composer at rest, which only a pane wide enough for
/// both halves draws. A streaming answer on an 18-column pane drops its
/// interrupt hint and draws the agents label alone, as a narrow idle pane does.
const CODEX_AT_REST_HINT: &str = "  ← for agents · ? for shortcuts";

fn codex_agents_hint(row: &str) -> bool {
    row.strip_prefix(CODEX_AGENTS_HINT).is_some_and(|rest| {
        let rest = rest.strip_prefix(" · ? for shortcuts").unwrap_or(rest);
        let cell = rest.trim_start_matches(' ');
        cell.is_empty() || (cell.len() < rest.len() && cell.starts_with("⚠ "))
    })
}

/// Whether `row` is the hint codex 0.174.0 draws instead of `? for shortcuts`
/// while its answer streams with no status row over the composer: the key, then
/// `to interrupt`, indented, alone or after the agents label. Only cells set
/// apart by a blank may follow. codex draws no such row under a composer at rest,
/// and no release before 0.174.0 draws one under a composer at all.
fn codex_interrupt_hint(row: &str) -> bool {
    let Some(row) = row.strip_prefix("  ") else {
        return false;
    };
    let row = row.strip_prefix("← for agents · ").unwrap_or(row);
    row.split_once(" to interrupt").is_some_and(|(key, rest)| {
        // A vim composer in insert mode asks for the key twice.
        let key = key.strip_suffix(" twice").unwrap_or(key);
        (rest.is_empty() || rest.starts_with(' '))
            && !key.is_empty()
            && !key.starts_with(' ')
            && !key.contains('·')
            && key.split(' ').count() <= 2
    })
}

/// The running turn `row` proves when it is codex's interrupt hint.
fn codex_hint_turn(row: &str) -> Option<FrameReading> {
    codex_interrupt_hint(row).then(|| FrameReading {
        state: HarnessState::Busy,
        current: Some(row.trim().to_owned()),
    })
}

/// How many rows a footer codex wraps itself was measured over.
const CODEX_FOOTER_ROWS: usize = 3;

/// The first footer row and the hint row of a blank-row frame codex 0.172 and
/// later draw, whose wrapped footer and hint [`codex_frame`] cannot cut.
///
/// Every doubt cuts nothing: one placeholder in the whole capture, no modal on
/// the nearest ink above it, one to three footer rows under a blank row, a
/// measured hint as the last ink, and no second row that reads as a footer.
fn codex_hinted_cut(capture: &str) -> Option<(String, String)> {
    let (footer, hint) = codex_hinted_rows(capture)?;
    Some((footer.into_iter().next()?, hint))
}

/// Keep the whole proven status line for cells beyond the model and effort.
fn codex_hinted_rows(capture: &str) -> Option<(Vec<String>, String)> {
    let placeholder = |row: &str| codex_placeholder(&normalized_row(row));
    let mut prompts = capture
        .lines()
        .enumerate()
        .filter(|(_, row)| placeholder(row));
    let (Some((prompt, _)), None) = (prompts.next(), prompts.next()) else {
        return None;
    };
    let rows: Vec<String> = capture.lines().map(codex_drawn).collect();
    let (above, below) = rows.split_at_checked(prompt)?;
    let (_, below) = below.split_first()?;
    let ink = |row: &&String| !row.is_empty();
    if above
        .iter()
        .rev()
        .find(ink)
        .is_some_and(|row| codex_modal(row))
    {
        return None;
    }
    let last = below.iter().rposition(|row| !row.is_empty())?;
    let (hint, below) = below.get(..=last)?.split_last()?;
    let first = below.iter().position(|row| !row.is_empty())?;
    let (gap, footer) = below.split_at_checked(first)?;
    let (head, rest) = footer.split_first()?;
    let indented = |row: &String| {
        row.strip_prefix("  ")
            .is_some_and(|text| !text.starts_with([' ', '›', '•', '└']))
    };
    if gap.is_empty()
        || footer.len() > CODEX_FOOTER_ROWS
        || !(codex_agents_hint(hint) || codex_interrupt_hint(hint))
        || !footer.iter().all(indented)
        || !codex_footer(head)
        || above.iter().chain(rest).any(|row| codex_footer(row))
    {
        return None;
    }
    Some((footer.to_vec(), hint.clone()))
}

/// The identity on the frame [`codex_hinted_cut`] cuts, a model and an effort
/// both known.
fn codex_wrapped_identity(capture: &str) -> Option<HarnessIdentity> {
    let identity = parse_codex_identity(&codex_hinted_cut(capture)?.0);
    (identity.model.is_some() && identity.effort.is_some()).then_some(identity)
}

/// One raw row with braille and no-break spaces as blanks and its right edge trimmed.
fn codex_drawn(row: &str) -> String {
    braille_as_blanks(row)
        .replace('\u{a0}', " ")
        .trim_end()
        .to_owned()
}

/// The footer's `<model> <effort>[ <tier>] · <rest>` split into model, effort and
/// rest. The tier word is read only from [`CODEX_TIERS`] and carries no meaning
/// here: a Fast-mode footer classifies and names its model and effort exactly as
/// the standard tier's footer does. The model is one word as drawn, or, from
/// codex 0.180.0, a [`CODEX_MODELS`] id drawn with a space in place of a hyphen
/// ([`codex_spaced_model`]), which then reads as the id itself.
fn codex_footer_parts(line: &str) -> Option<(&str, &str, &str)> {
    let (model_effort, path) = line.split_once(" · ")?;
    let (model, rest) = codex_spaced_model(model_effort).unwrap_or_else(|| {
        let text = model_effort.trim_start();
        text.split_once(char::is_whitespace).unwrap_or((text, ""))
    });
    let mut words = rest.split_whitespace();
    let effort = words.next()?;
    let tier_known = words.next().is_none_or(|tier| CODEX_TIERS.contains(&tier));
    (tier_known && words.next().is_none() && !path.is_empty()).then_some((model, effort, path))
}

/// The [`CODEX_MODELS`] id that `text` starts with when it draws the model name
/// with a space where the id has a hyphen, and what follows the name. codex
/// 0.180.0 draws `GPT-6.2 Sol high`, where 0.179.0 drew `GPT-6.2-Sol high`
/// (fixtures `codex-*-0.180.0-*.esc`). The name is read only as the WHOLE of one
/// listed id: each hyphen of the id may be drawn as a hyphen or as a single space,
/// ASCII case is ignored, at least one space is drawn and a space follows the name.
/// A name drawn with hyphens only is left to [`codex_footer_parts`]'s one-word
/// read, which names no model that is not listed but still proves its frame. A
/// spaced name that is not a whole listed id (`GPT-9 Foo`, `GPT-6.2 Sol-x`) is left
/// to the same read, which takes its second word for the effort and rejects it.
fn codex_spaced_model(text: &str) -> Option<(&'static str, &str)> {
    let text = text.trim_start();
    CODEX_MODELS.iter().find_map(|id| {
        let drawn = text.get(..id.len())?;
        let rest = text.get(id.len()..)?;
        let same = id.bytes().zip(drawn.bytes()).all(|(want, got)| {
            if want == b'-' {
                matches!(got, b'-' | b' ')
            } else {
                want == got.to_ascii_lowercase()
            }
        });
        (same && drawn.contains(' ') && rest.starts_with(' ')).then_some((*id, rest))
    })
}

/// The service-tier words codex draws after the effort in its footer, as drawn
/// (lowercase). A CLOSED list: a tier word that is not here leaves the footer
/// unread, so the seat stays Unknown and no charter turn is admitted on a guess.
/// The standard tier draws no word. STANDING OBLIGATION, like [`CODEX_MODELS`] —
/// add a word only from a real capture. `fast` was measured in a codex 0.177.4
/// pane started with `-c service_tier=priority` (fixtures
/// `codex-{idle,busy}-fast-0.177.4-199x39.esc`).
const CODEX_TIERS: [&str; 1] = ["fast"];

/// The model ids codex's `-m` takes. A CLOSED list with the same STANDING
/// OBLIGATION as [`CLAUDE_MODELS`]. codex 0.156 draws a known id by its catalog
/// name (`GPT-6-Sol`), which its API refuses as a model, and codex's
/// observation is replayed into `-m` — so a footer model is matched ignoring
/// ASCII case and read as THIS list's spelling, never as drawn. `gpt-6.2-sol` was
/// measured in a codex 0.172 pane; `gpt-6.2-astra` comes from the client catalog alone;
/// `gpt-6.3-astra` was measured in a codex 0.177.4 pane, which launched it with `-m`
/// (fixtures `codex-{idle,busy}-fast-wrapped-0.177.4-80x23.esc`). codex 0.180.0
/// draws a listed model with a space for a hyphen (`GPT-6.2 Sol`, `GPT-6.3 Astra`,
/// fixtures `codex-*-0.180.0-*.esc`), which [`codex_spaced_model`] reads as the id.
const CODEX_MODELS: [&str; 11] = [
    "gpt-5.6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-6-astra",
    "gpt-6-luna",
    "gpt-6-sol",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6.2-astra",
    "gpt-6.2-sol",
    "gpt-6.3-astra",
];

fn parse_codex_identity(line: &str) -> HarnessIdentity {
    let Some((model_token, effort_token, _path)) = codex_footer_parts(line) else {
        return HarnessIdentity::default();
    };
    let model = CODEX_MODELS
        .iter()
        .find(|id| id.eq_ignore_ascii_case(model_token))
        .map(|id| (*id).to_owned());
    let effort = valid_effort(effort_token).then(|| effort_token.to_owned());
    HarnessIdentity { model, effort }
}

/// Codex 0.180 draws the status directly under the lower rule. When it
/// knows the terminal background it shades the box and leaves a blank gap
/// instead. Read only the rows below the last empty prompt in either layout.
fn codex_launch_status(plain: &str) -> Option<String> {
    let rows: Vec<String> = main_thread(plain).lines().map(str::to_owned).collect();
    let prompt = codex_prompt(&rows)?;
    if !codex_placeholder(&normalized_row(&rows[prompt])) {
        return None;
    }
    let (over, below) = if let Some(lower) = ruled_end(&rows, prompt) {
        if lower != prompt + 1 {
            return None;
        }
        (&rows[..prompt - 1], &rows[lower + 1..])
    } else {
        let over = &rows[..prompt];
        let below = &rows[prompt + 1..];
        if over.last().is_some_and(|row| rule_cells(row).is_some()) {
            return None;
        }
        let first = below.iter().position(|row| codex_ink(row))?;
        if first == 0 {
            return None;
        }
        (over, &below[first..])
    };
    let above = over
        .iter()
        .rev()
        .map(|row| braille_blanked(row))
        .find(|row| !row.is_empty());
    let under: Vec<String> = below.iter().map(|row| codex_drawn(row)).collect();
    // A held paste can put its wait below the model row (0.174).
    if above.as_deref().is_some_and(codex_modal)
        || under
            .iter()
            .any(|row| row.trim_start().starts_with("Waiting for startup"))
    {
        return None;
    }
    Some(braille_blanked(codex_footer_head(&under)?))
}

/// Before the folder question the empty box shows only the shortcut hint.
pub(crate) fn codex_starting(plain: &str) -> bool {
    codex_launch_status(plain).as_deref() == Some(CODEX_HINT_ROW)
}

/// A custom status line can show just the folder or leave only the context hint.
pub(crate) fn codex_first_turn_ready(plain: &str) -> bool {
    codex_launch_status(plain).is_some_and(|head| head != CODEX_HINT_ROW)
}

/// A full-width drawn rule: only `─` cells, at least ten of them, the shape
/// `crate::deliver::region::ruled_prompt` fences agy's composer with. The
/// region helper is private, so this mirrors its measured shape.
fn full_rule(row: &str) -> bool {
    row.starts_with('─') && row.chars().all(|cell| cell == '─') && row.chars().count() >= 10
}

/// A rail composer box's bottom edge: the row's first two cells are the
/// corner and underline start of `crate::deliver::region::BoxTable`'s measured
/// tables — opencode's `╹▀`, grok's `╰─`.
fn is_box_edge(row: &str, edge: (char, char)) -> bool {
    let mut cells = row.chars();
    cells.next() == Some(edge.0) && cells.next() == Some(edge.1)
}

/// opencode's measured box: `┃` rails, `╹▀` edge.
const HEAVY_EDGE: (char, char) = ('╹', '▀');

/// grok's measured box: `│` rails, `╰─` edge.
const ROUNDED_EDGE: (char, char) = ('╰', '─');

/// Grok's measured bottom slack: the rounded box's bottom edge sits exactly
/// two rows above the last ink at every captured size, the same `Some(2)`
/// `crate::deliver::region::composed_ui` passes for readiness.
const GROK_BOTTOM_SLACK: usize = 2;

/// opencode's measured upper bound: at the tracked specimen the heavy edge
/// sits seven rows above the last ink (hint, tip and path rows below it).
/// Readiness leaves the heavy rail unanchored because its markers vary;
/// identity reads the same geometry with the measured gap as a ceiling, so a
/// box quoted in scrollback with more rows below it is output, not input.
const OPENCODE_MAX_BOTTOM_SLACK: usize = 7;

/// Muse's composer footer: `model · effort · path · mode`, drawn directly
/// under the composer's closing rule. The rule above the LAST drawn row is
/// the anchor: a footer-shaped transcript row above it is never the current
/// frame. A capture whose composer is absent is out of scope for this
/// grammar — the footer is read only from the bottom pair, so such a capture
/// reads as unobserved rather than as a quoted footer.
fn current_muse_identity(capture: &str) -> HarnessIdentity {
    let lines = clean_lines(capture);
    let Some((footer, before)) = lines.split_last() else {
        return HarnessIdentity::default();
    };
    if !before.last().is_some_and(|line| full_rule(line)) {
        return HarnessIdentity::default();
    }
    let fields: Vec<&str> = footer.split(" · ").collect();
    let [model, effort, _path, mode] = fields.as_slice() else {
        return HarnessIdentity::default();
    };
    if model.is_empty() || mode.is_empty() || !valid_effort(effort) {
        return HarnessIdentity::default();
    }
    HarnessIdentity {
        model: Some((*model).to_owned()),
        effort: Some((*effort).to_owned()),
    }
}

/// `OpenCode` 2's welcome screen parks its version token (`2.2.1`) on the
/// screen's last row, past the ceiling at tall sizes (measured 120x40: 14 rows
/// below the edge). The token is ignored ONLY on that measured layout: the last
/// ink row is a lone version token, one ink row (the hint row) sits between it
/// and the bottom-most edge, and a wordmark of at least three `█▀▄` rows is
/// drawn above the box. A version token alone proves nothing.
fn opencode_welcome_layout(rows: &[Cow<'_, str>], edge: usize, last: usize) -> bool {
    let version = rows[last].split('.').collect::<Vec<_>>();
    let token = version.len() > 1
        && version
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
    let hint_rows = rows[edge + 1..last]
        .iter()
        .filter(|row| !row.is_empty())
        .count();
    let top = rows[..edge]
        .iter()
        .rposition(|row| !row.starts_with('┃'))
        .map_or(0, |index| index + 1);
    let mut run = 0;
    let wordmark = rows[..top].iter().any(|row| {
        let drawn = !row.is_empty()
            && row
                .chars()
                .all(|cell| matches!(cell, '█' | '▀' | '▄' | ' '));
        run = if drawn { run + 1 } else { 0 };
        run >= 3
    });
    token && hint_rows == 1 && wordmark
}

/// opencode's composer status row `mode · model · effort`, drawn directly
/// above the bottom-most `╹▀` heavy edge, which must itself sit within the
/// measured slack of the screen's last ink. The ceiling alone is not the
/// protection: a quoted status+edge pair reads as observed at any slack from
/// zero up to the measured ceiling, and only a pair stranded further than the
/// ceiling is refused. What protects the live frame is that the edge must be
/// the BOTTOM-MOST one and sit at that position, not the bound itself.
fn current_opencode_identity(capture: &str) -> HarnessIdentity {
    // A styled capture reads as the text `capture-pane -p` would have printed.
    let plain = crate::sgr::plain_text(capture);
    let rows = raw_lines(&plain);
    let Some(edge) = rows.iter().rposition(|row| is_box_edge(row, HEAVY_EDGE)) else {
        return HarnessIdentity::default();
    };
    let Some(last) = last_ink(&rows) else {
        return HarnessIdentity::default();
    };
    if last.saturating_sub(edge) > OPENCODE_MAX_BOTTOM_SLACK
        && !opencode_welcome_layout(&rows, edge, last)
    {
        return HarnessIdentity::default();
    }
    let Some(status) = edge.checked_sub(1).and_then(|index| rows.get(index)) else {
        return HarnessIdentity::default();
    };
    // The sidebar shares the status row past the box's own width (measured
    // opencode 1.18.31, width 125 and above with history), so the row is
    // clipped to the edge run BEFORE the split, or the path tail joins the
    // effort field. The run is counted the way `region` clips its interior.
    let run = rows[edge]
        .chars()
        .skip(1)
        .take_while(|&cell| cell == '▀')
        .count();
    let clipped: String = status.chars().take(1 + run).collect();
    let Some(rest) = clipped.strip_prefix('┃') else {
        return HarnessIdentity::default();
    };
    let Some(fields) = crate::deliver::region::heavy_rail_status(rest) else {
        return HarnessIdentity::default();
    };
    let [_, model, effort] = fields.as_slice() else {
        return HarnessIdentity::default();
    };
    if !valid_effort(effort) {
        return HarnessIdentity::default();
    }
    HarnessIdentity {
        model: Some((*model).to_owned()),
        effort: Some((*effort).to_owned()),
    }
}

/// Grok's composer bottom border carries the status text
/// `… · model (effort) · …`. The border is the anchor and it must be the
/// bottom-most `╰─` edge at exactly the measured slack from the last ink: the
/// same bordered row quoted above a live frame proves nothing, and a border
/// stranded with MORE than the measured slack of rows below it proves
/// nothing. At exactly the measured slack it is indistinguishable from the
/// live frame and is read.
fn current_grok_identity(capture: &str) -> HarnessIdentity {
    let rows = raw_lines(capture);
    let Some(border) = rows.iter().rposition(|row| is_box_edge(row, ROUNDED_EDGE)) else {
        return HarnessIdentity::default();
    };
    let Some(last) = last_ink(&rows) else {
        return HarnessIdentity::default();
    };
    if border + GROK_BOTTOM_SLACK != last {
        return HarnessIdentity::default();
    }
    let inner = rows[border].trim_start_matches('╰').trim_end_matches('╯');
    let mut found: Option<(&str, &str)> = None;
    for segment in inner.split(" · ") {
        let Some((model, effort)) = segment.rsplit_once(" (") else {
            continue;
        };
        let Some(effort) = effort.strip_suffix(')') else {
            continue;
        };
        if model.is_empty() || !valid_effort(effort) {
            continue;
        }
        if found.is_some() {
            // Two parenthesized efforts on one border: ambiguous, unobserved.
            return HarnessIdentity::default();
        }
        found = Some((model, effort));
    }
    found.map_or_else(HarnessIdentity::default, |(model, effort)| {
        HarnessIdentity {
            model: Some(model.to_owned()),
            effort: Some(effort.to_owned()),
        }
    })
}

/// Agy's model label: the LAST drawn row's trailing `model · effort`, set
/// apart from a hint on its left by a run of spaces, with the composer's own
/// full-width rule within the three rows above it. The folder-trust modal
/// draws the same label without any rule and is unobserved, never the live
/// frame. Refused is only an interior separator in the model (after the
/// two-space split); a sentence that merely ENDS in ` · <effort>` with no such
/// separator still reads as observed. A
/// wrapped label continuation cannot arrive as its own row: the watchdog
/// captures with `capture-pane -p -J`, which joins wrapped rows
/// (tmux.rs:993), so the grammar is never handed one.
fn current_agy_identity(capture: &str) -> HarnessIdentity {
    let rows = raw_lines(capture);
    let Some(last) = last_ink(&rows) else {
        return HarnessIdentity::default();
    };
    if !rows[last.saturating_sub(3)..last]
        .iter()
        .any(|row| full_rule(row))
    {
        return HarnessIdentity::default();
    }
    let Some((left, effort)) = rows[last].rsplit_once(" · ") else {
        return HarnessIdentity::default();
    };
    if !valid_effort(effort) {
        return HarnessIdentity::default();
    }
    // The hint on the left is separated by a run of spaces; a label-only row
    // has none. Either way the separator must not survive into the model.
    let model = left
        .rsplit_once("  ")
        .map_or(left, |(_, model)| model)
        .trim();
    if model.is_empty() || model.contains(" · ") {
        return HarnessIdentity::default();
    }
    HarnessIdentity {
        model: Some(model.to_owned()),
        effort: Some(effort.to_owned()),
    }
}

fn valid_effort(value: &str) -> bool {
    matches!(value, "low" | "medium" | "high" | "xhigh" | "max" | "ultra")
}

#[cfg(test)]
mod tests {
    use super::{
        CODEX_HINT_ROW, CODEX_TIP_ROW, HarnessIdentity, HarnessState, IdleCarry, background_work,
        classify, clean_lines, current_identity, decode_idle, encode_idle, has_human_draft,
        is_effort_word, observable, observed_from_option, observed_identity, read_frame,
        standing_limit,
    };
    use crate::sgr::plain_text;
    use crate::tool::ToolKind;
    use crate::watchdog::limit_rows;

    const TOOLS: [ToolKind; 8] = [
        ToolKind::Claude,
        ToolKind::Codex,
        ToolKind::Gemini,
        ToolKind::Agy,
        ToolKind::Grok,
        ToolKind::Muse,
        ToolKind::OpenCode,
        ToolKind::Unknown,
    ];

    #[test]
    fn warnings_below_an_old_box_hide_its_context_use() {
        let old = include_str!("../../tests/fixtures/codexcontext/codex-idle-0.180.0-80x23.txt");
        let dialog = include_str!("../../tests/fixtures/codex-warning/startup-80.txt");
        assert_eq!(super::codex_usage(old), Some(87));
        assert_eq!(super::codex_usage(&format!("{old}\n{dialog}")), None);
    }

    /// A tool without a composer grammar names no empty row.
    #[test]
    fn the_empty_composer_row_follows_the_tools_composer_model() {
        for tool in TOOLS {
            let want = match tool {
                // The two tools that draw claude's bordered box.
                ToolKind::Claude | ToolKind::Muse => Some("❯"),
                ToolKind::Codex => Some("› Ask Codex to do anything"),
                _ => None,
            };
            assert_eq!(super::empty_composer_row(tool), want, "{tool:?}");
        }
    }

    /// The measured fresh start of Claude Code 2.1.332 is idle, for a dictation
    /// and for every other reader.
    mod startup {
        use super::super::{HarnessState, classify, dictation_start_state};
        use crate::tool::ToolKind;

        const BANNER: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-startup-effort-2.1.332-120x40.txt"
        );
        const NOTICES: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-startup-notices-2.1.332-120x41.txt"
        );
        const LOGIN: &str = "⚠ Your login expires in 3 days · run /login to renew";
        const EFFORT: &str = "◐ medium · /effort";
        const WEEKLY: &str = "You've used 84% of your weekly limit · resets Nov 30 at 3am (Europe/Vienna) · try /model opus · more runway";
        const SPINNER: &str = "✻ Enchanting… (12s · esc to interrupt)";
        const DONE: &str = "✻ Worked for 2s · done 9:10 PM";
        const COMPACTED: &str = "  ⎿  Compacted (ctrl+o to see full summary)";

        fn state(frame: &str) -> HarnessState {
            dictation_start_state(frame, ToolKind::Claude)
        }

        /// `frame` with the three banner rows removed.
        fn bannerless(frame: &str) -> String {
            let rows: Vec<&str> = frame.lines().collect();
            let at = rows
                .iter()
                .position(|row| row.contains("Claude Code v2.1.332"))
                .unwrap_or_default();
            let mut kept = rows[..at].to_vec();
            kept.extend_from_slice(rows.get(at + 3..).unwrap_or_default());
            kept.join("\n") + "\n"
        }

        /// `frame` with `row` directly above the whole row that holds `needle`.
        /// The row of the notice keeps its own indent.
        fn above_row(frame: &str, needle: &str, row: &str) -> String {
            let notice = frame.lines().find(|line| line.contains(needle));
            let notice = notice.expect("the notice");
            frame.replacen(notice, &format!("{row}\n{notice}"), 1)
        }

        #[test]
        fn the_measured_fresh_start_is_idle() {
            assert!(
                BANNER.contains(EFFORT) && NOTICES.contains(LOGIN) && NOTICES.contains(WEEKLY),
                "premise"
            );
            for frame in [BANNER, NOTICES] {
                assert_eq!(state(frame), HarnessState::Idle);
                assert_eq!(classify(frame, ToolKind::Claude), HarnessState::Idle);
            }
            for tool in [ToolKind::Codex, ToolKind::Muse, ToolKind::Unknown] {
                assert_eq!(dictation_start_state(BANNER, tool), HarnessState::Unknown);
                assert_eq!(classify(BANNER, tool), HarnessState::Unknown);
            }
        }

        #[test]
        fn the_generic_verdict_stands_for_every_other_frame() {
            for frame in [
                include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt"),
                include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt"),
            ] {
                assert_ne!(classify(frame, ToolKind::Claude), HarnessState::Unknown);
                assert_eq!(state(frame), classify(frame, ToolKind::Claude));
            }
            let effort_gone = bannerless(BANNER).replace(EFFORT, "");
            assert_eq!(
                state(&effort_gone),
                HarnessState::Idle,
                "an empty transcript"
            );
        }

        /// The row behind the measured notices tells the state, with the
        /// banner above it or without: a spinner is busy, a finished or
        /// compacted turn is idle.
        #[test]
        fn a_turn_behind_the_notices_tells_the_state() {
            for (row, want) in [
                (SPINNER, HarnessState::Busy),
                (DONE, HarnessState::Idle),
                (COMPACTED, HarnessState::Idle),
            ] {
                let behind_effort = above_row(BANNER, EFFORT, row);
                let behind_notices = above_row(NOTICES, LOGIN, row);
                assert_ne!(behind_effort, BANNER, "premise: {row}");
                assert_ne!(behind_notices, NOTICES, "premise: {row}");
                for frame in [
                    behind_effort.clone(),
                    behind_notices.clone(),
                    bannerless(&behind_effort),
                    bannerless(&behind_notices),
                ] {
                    assert_eq!(classify(&frame, ToolKind::Claude), want, "{frame}");
                    assert_eq!(state(&frame), want, "{frame}");
                }
            }
        }

        const UNFAMILIAR: &str = "Unrecognized vendor state";

        /// The screen above the banner is older than this start of Claude.
        #[test]
        fn a_row_above_the_banner_says_nothing() {
            for frame in [
                format!("{UNFAMILIAR}\n{BANNER}"),
                format!("{UNFAMILIAR}\n{NOTICES}"),
                format!("{DONE}\n{NOTICES}"),
            ] {
                assert_eq!(state(&frame), HarnessState::Idle, "{frame}");
                assert_eq!(classify(&frame, ToolKind::Claude), HarnessState::Idle);
            }
        }

        /// Every other row from the banner to the box counts: one the reading
        /// cannot place refuses wherever it sits, and so does a turn that is
        /// not directly behind the notices.
        #[test]
        fn a_row_outside_the_measured_shape_is_unknown_wherever_it_sits() {
            let between = BANNER.replacen("▝▜██████▀", &format!("{UNFAMILIAR}\n▝▜██████▀"), 1);
            let covered = NOTICES.replacen(LOGIN, &format!("{DONE}\n{UNFAMILIAR}\n{LOGIN}"), 1);
            for frame in [
                BANNER.replacen(EFFORT, UNFAMILIAR, 1),
                NOTICES.replacen(LOGIN, &format!("{LOGIN}\n{UNFAMILIAR}"), 1),
                between,
                covered,
                bannerless(NOTICES),
            ] {
                assert_ne!(frame, BANNER);
                assert_ne!(frame, NOTICES);
                assert_eq!(state(&frame), HarnessState::Unknown, "{frame}");
                assert_eq!(classify(&frame, ToolKind::Claude), HarnessState::Unknown);
            }
        }

        /// Only the measured notice shapes are skipped: a row that merely looks
        /// like one makes the frame no fresh start.
        #[test]
        fn a_row_shaped_like_a_notice_is_no_notice() {
            for (row, near) in [
                (LOGIN, "⚠ Your login expires in soon · run /login to renew"),
                (
                    LOGIN,
                    "⚠ Your login expires in 3 days · run /login to renew now",
                ),
                (
                    WEEKLY,
                    "You've used many% of your weekly limit · resets Nov 30 at 3am (Europe/Vienna) · try /model opus · more runway",
                ),
                (
                    WEEKLY,
                    "You've used 84% of your weekly limit · resets  · try /model opus · more runway",
                ),
                (
                    WEEKLY,
                    "You've used 84% of your weekly limit · resets Nov 30 at 3am · try /model opus · more runway · act now",
                ),
                (
                    WEEKLY,
                    "You've used 84% of your weekly limit · resets Nov 30 at 3am (Europe/Vienna)",
                ),
            ] {
                let frame = NOTICES.replacen(row, near, 1);
                assert_ne!(frame, NOTICES, "premise: {near}");
                assert_eq!(state(&frame), HarnessState::Unknown, "{near}");
            }
            // The first two end where the measured row ends.
            for near in [
                "  ◐ high · /effort",
                "● medium · /effort",
                "◐ medium · /effort now",
            ] {
                let frame = BANNER.replacen(EFFORT, near, 1);
                assert_ne!(frame, BANNER, "premise: {near}");
                assert_eq!(state(&frame), HarnessState::Unknown, "{near}");
            }
        }

        #[test]
        fn a_partial_or_reordered_banner_is_no_fresh_start() {
            let rows: Vec<&str> = BANNER.lines().collect();
            let at = rows
                .iter()
                .position(|row| row.contains("Claude Code v2.1.332"))
                .unwrap_or_default();
            let mut swapped = rows.clone();
            swapped.swap(at, at + 1);
            assert_eq!(state(&(swapped.join("\n") + "\n")), HarnessState::Unknown);
            let mut missing = rows.clone();
            missing.remove(at);
            assert_eq!(state(&(missing.join("\n") + "\n")), HarnessState::Unknown);
            let doubled = BANNER.replacen(EFFORT, &format!("{}\n{EFFORT}", rows[at]), 1);
            assert_eq!(state(&doubled), HarnessState::Unknown);
        }
    }

    mod dictation {
        use super::super::{Dictation, HarnessState, classify, dictation};
        use crate::tool::ToolKind;

        const IDLE: &str =
            include_str!("../../tests/fixtures/harness-state/claude-voice-idle-2.1.332-120x40.txt");
        const WARMING: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-warming-2.1.332-120x40.txt"
        );
        const WARMING_ESC: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-warming-2.1.332-120x40.esc"
        );
        const BUSY: &str =
            include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt");
        const MODE_ROW: &str = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";

        fn with_mode_suffix(suffix: &str) -> String {
            IDLE.replace(" · ← for agents", suffix)
        }

        /// A dictation the frame grammar cannot place still classifies Busy:
        /// the positive voice read runs before the ordinary grammar, so the
        /// verdict, the readiness wait and every effect gate agree.
        #[test]
        fn an_active_dictation_classifies_busy_where_the_frame_grammar_reads_none() {
            let staged = WARMING.replace("❯\u{a0}", "❯\u{a0}a draft the human typed");
            assert_ne!(staged, WARMING, "the composer row takes the draft");
            assert_eq!(super::super::read_claude(&staged), None);
            assert_eq!(dictation(&staged, ToolKind::Claude), Dictation::Warming);
            assert_eq!(classify(&staged, ToolKind::Claude), HarnessState::Busy);
        }

        #[test]
        fn the_measured_warmup_reads_warming_and_the_idle_frame_proves_nothing() {
            assert_eq!(dictation(IDLE, ToolKind::Claude), Dictation::Clear);
            assert_eq!(dictation(BUSY, ToolKind::Claude), Dictation::Clear);
            // A styled capture reads the rows it prints, the same state.
            let printed = crate::sgr::plain_text(WARMING_ESC);
            for frame in [WARMING, printed.as_str(), WARMING_ESC] {
                assert_eq!(dictation(frame, ToolKind::Claude), Dictation::Warming);
            }
            // `classify` reads plain captures; the redacted row above the box
            // reads Unknown, and a dictation in the footer still reads Busy.
            assert_eq!(classify(IDLE, ToolKind::Claude), HarnessState::Unknown);
            assert_eq!(classify(WARMING, ToolKind::Claude), HarnessState::Busy);
            assert!(!Dictation::Clear.active() && !Dictation::Unread.active());
        }

        const HOLD_ESC: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-holding-2.1.332-120x41.esc"
        );
        const INTERIM_ESC: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-interim-2.1.332-120x41.esc"
        );
        /// The measured interim box content, which the cases below replace.
        const INTERIM_BOX: &str = "\u{1b}[38;5;246mTerm.\u{1b}[38;5;110m▅\u{1b}[39m";

        fn holding_with(content: &str) -> bool {
            assert!(INTERIM_ESC.contains(INTERIM_BOX));
            let frame = INTERIM_ESC.replacen(INTERIM_BOX, content, 1);
            dictation(&frame, ToolKind::Claude) == Dictation::Holding
        }

        /// A styled capture proves a recording by its runs alone: the plain
        /// one-bar rule does not apply to it.
        #[test]
        fn a_styled_bar_in_the_default_colour_proves_no_recording() {
            assert_eq!(dictation(HOLD_ESC, ToolKind::Claude), Dictation::Holding);
            let default_bar = HOLD_ESC.replacen("\u{1b}[38;5;244m▁", "▁", 1);
            assert_ne!(default_bar, HOLD_ESC);
            let state = dictation(&default_bar, ToolKind::Claude);
            assert_eq!(state, Dictation::Transcribing, "the label still blocks");
            let printed = crate::sgr::plain_text(&default_bar);
            assert_eq!(dictation(&printed, ToolKind::Claude), Dictation::Holding);
        }

        /// The box shapes the acceptance tests leave open: where a lone bar
        /// sits, how a continuation row starts, and where a bar may stand.
        #[test]
        fn styled_hold_reads_only_the_measured_box_shapes() {
            let bar = "\u{1b}[38;5;110m▅\u{1b}[39m";
            let words = "\u{1b}[38;5;246mone two three";
            assert!(holding_with(&format!("{words}\n  four{bar}")));
            for (content, why) in [
                (format!(" {bar}"), "a lone bar one column late"),
                (format!("\n  {bar}"), "a lone bar on a continuation row"),
                (
                    format!("{words}\n  {bar}"),
                    "a bar alone below the interim text",
                ),
                (
                    format!("{words}\n four{bar}"),
                    "a continuation indented one column",
                ),
                (
                    format!("{words}\n   four{bar}"),
                    "a continuation indented three columns",
                ),
                (
                    format!("\u{1b}[38;5;246mTe▅rm.{bar}"),
                    "a bar inside the interim run",
                ),
                (format!("\u{1b}[38;5;246mTerm.{bar}{bar}"), "two bars"),
                (String::new(), "an empty box"),
            ] {
                assert!(!holding_with(&content), "{why}");
            }
        }

        #[test]
        fn only_claude_footer_rows_count() {
            for tool in [ToolKind::Muse, ToolKind::Codex, ToolKind::OpenCode] {
                assert_eq!(dictation(WARMING, tool), Dictation::Unread, "{tool:?}");
            }
            assert_ne!(classify(WARMING, ToolKind::Muse), HarnessState::Busy);
            let quoted =
                format!("listening… keep holding… Transcribing… ● REC tap to send\n{IDLE}");
            assert_eq!(dictation(&quoted, ToolKind::Claude), Dictation::Clear);
            let status = IDLE.replace("📁 cwd", "📁 voice-recording 🌿 listening");
            assert_ne!(status, IDLE);
            assert_eq!(
                dictation(&status, ToolKind::Claude),
                Dictation::Clear,
                "the status line is the user's text"
            );
            let draft = IDLE.replace("❯\u{a0}", "❯\u{a0}keep holding… listening…");
            assert_ne!(draft, IDLE, "the fixture prompt row is `❯` NBSP");
            assert_eq!(dictation(&draft, ToolKind::Claude), Dictation::Clear);
        }

        #[test]
        fn the_provisional_and_unmeasured_voice_words_fail_closed() {
            for (suffix, want) in [
                (" · listening…", Dictation::Transcribing),
                (" · ● REC · tap to send", Dictation::Transcribing),
                (" · Transcribing…", Dictation::Transcribing),
                (" · voice ready", Dictation::Transcribing),
                (" · REC 0:03", Dictation::Transcribing),
                (" · keep holding… more", Dictation::Transcribing),
            ] {
                let frame = with_mode_suffix(suffix);
                assert_eq!(dictation(&frame, ToolKind::Claude), want, "{suffix}");
                assert!(want.active());
            }
        }

        /// The measured tap row sits above the box: below it a lone `REC`, like
        /// the old provisional pair, fails closed as an unmeasured state.
        #[test]
        fn a_lone_rec_without_the_send_hint_is_not_a_tap_recording() {
            let frame = with_mode_suffix(" · ● REC");
            assert_eq!(dictation(&frame, ToolKind::Claude), Dictation::Transcribing);
        }

        /// A draft that wraps inside the box is the human's text, whatever it
        /// says: the footer starts below the box's bottom border, never at the
        /// draft's second row.
        #[test]
        fn a_wrapped_draft_row_that_names_voice_is_not_the_footer() {
            let wrapped = IDLE.replace(
                "❯\u{a0}",
                "❯\u{a0}please record\n  the voice memo, listening…\n  Transcribing… ● REC ",
            );
            assert_ne!(wrapped, IDLE, "the fixture prompt row is `❯` NBSP");
            assert_eq!(dictation(&wrapped, ToolKind::Claude), Dictation::Clear);
        }

        /// The measured hold needs its one-row box: a draft of two rows whose
        /// first row is a bar is the human's text, so the label above it only
        /// blocks keys and proves no recording.
        #[test]
        fn a_bar_on_the_first_row_of_a_longer_draft_is_no_waveform() {
            const HOLD: &str = include_str!(
                "../../tests/fixtures/harness-state/claude-voice-holding-2.1.332-120x41.txt"
            );
            assert_eq!(dictation(HOLD, ToolKind::Claude), Dictation::Holding);
            let two_rows = HOLD.replacen("❯\u{a0}▁", "❯\u{a0}▁\n  and a second draft row", 1);
            assert_ne!(
                two_rows, HOLD,
                "the fixture prompt row is `❯` NBSP and a bar"
            );
            assert_eq!(
                dictation(&two_rows, ToolKind::Claude),
                Dictation::Transcribing
            );
        }

        const SCROLLED_ABOVE_336: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-scrolled-above-2.1.336-80x24.esc"
        );
        const SCROLLED_ABOVE_337: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-scrolled-above-2.1.337-80x24.esc"
        );
        const SCROLLED_BELOW_337: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-scrolled-below-2.1.337-80x24.esc"
        );
        const SCROLLED_BOTH_337: &str = include_str!(
            "../../tests/fixtures/harness-state/claude-scrolled-both-2.1.337-80x24.esc"
        );
        const TALL_336: &str =
            include_str!("../../tests/fixtures/harness-state/claude-tall-draft-2.1.336-110x35.esc");
        /// The label row the 2.1.336 scrolled frame draws above its border.
        const EDIT_HINT: &str = "ctrl+g to edit in VS Code";

        /// Claude Code 2.1.336 and 2.1.337 scroll a draft taller than the box
        /// and draw `─── ↑ N more ───` / `─── ↓ N more ───` as its borders. With
        /// a readable footer and no voice label, the frame is as clear as the
        /// same draft unscrolled at 110x35, styled or printed.
        #[test]
        fn a_scrolled_box_with_a_readable_footer_reads_clear() {
            for frame in [
                SCROLLED_ABOVE_336,
                SCROLLED_ABOVE_337,
                SCROLLED_BELOW_337,
                SCROLLED_BOTH_337,
                TALL_336,
            ] {
                let printed = crate::sgr::plain_text(frame);
                assert_eq!(dictation(frame, ToolKind::Claude), Dictation::Clear);
                assert_eq!(dictation(&printed, ToolKind::Claude), Dictation::Clear);
            }
        }

        /// The labels above the box still hold a scrolled box: they sit on the
        /// row directly above its scrolled upper border.
        #[test]
        fn a_voice_label_above_a_scrolled_border_still_holds() {
            assert!(SCROLLED_ABOVE_336.contains(EDIT_HINT));
            for (label, want) in [
                ("Transcribing…", Dictation::Transcribing),
                ("⏺ REC · tap to send", Dictation::Tapping),
                ("listening…", Dictation::Transcribing),
            ] {
                let frame = SCROLLED_ABOVE_336.replacen(EDIT_HINT, label, 1);
                let printed = crate::sgr::plain_text(&frame);
                assert_eq!(dictation(&frame, ToolKind::Claude), want, "{label}");
                assert_eq!(dictation(&printed, ToolKind::Claude), want, "{label}");
                assert!(want.active());
            }
            // A draft row that starts with `❯` under the scrolled border is no
            // prompt: the label above the border still holds the key.
            let notice =
                "tmux focus-events off · add 'set -g focus-events on' to ~/.tmux.conf and re…";
            let draft_row = "\n  jumps over the lazy dog 03.";
            let labelled = SCROLLED_BOTH_337.replacen(notice, "Transcribing…", 1);
            let prompt_like = labelled.replacen(draft_row, "\n  ❯ jumps over the lazy dog 03.", 1);
            assert_ne!(labelled, SCROLLED_BOTH_337, "the row above the border");
            assert_ne!(prompt_like, labelled, "a visible draft row");
            for frame in [labelled.as_str(), prompt_like.as_str()] {
                let printed = crate::sgr::plain_text(frame);
                let state = dictation(frame, ToolKind::Claude);
                assert_eq!(state, Dictation::Transcribing);
                assert_eq!(dictation(&printed, ToolKind::Claude), state);
            }
        }

        /// What still fails closed on a scrolled box: a voice word in the
        /// mode row, a footer row ae cannot classify, a scrolled border with no
        /// row above it for a label, and a box with no lower border.
        #[test]
        fn a_scrolled_box_fails_closed_where_the_plain_box_does() {
            let printed = crate::sgr::plain_text(SCROLLED_ABOVE_336);
            let mode = "⏵⏵ bypass permissions on (shift+tab to cycle)";
            assert!(printed.contains(mode));
            let warming = printed.replacen(mode, &format!("{mode} · keep holding…"), 1);
            assert_eq!(dictation(&warming, ToolKind::Claude), Dictation::Warming);
            let unknown = format!("{}\n  ⧉ In notes.md\n", printed.trim_end());
            assert_eq!(dictation(&unknown, ToolKind::Claude), Dictation::Unread);
            let at = printed.find("─── ↑").expect("the scrolled border");
            let topmost = &printed[at..];
            assert_eq!(dictation(topmost, ToolKind::Claude), Dictation::Unread);
            let rows: Vec<&str> = printed.lines().collect();
            let bottom = rows
                .iter()
                .rposition(|row| row.starts_with("────"))
                .expect("the lower border");
            let open = rows
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != bottom)
                .map(|(_, row)| *row)
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(dictation(&open, ToolKind::Claude), Dictation::Unread);
            // A scrolled border on the capture's last row shows no box row.
            let end = at + printed[at..].find('\n').expect("a row after the border");
            assert_eq!(
                dictation(&printed[..end], ToolKind::Claude),
                Dictation::Unread
            );
        }

        /// A scrolled box's first visible row is the row directly under its
        /// `↑` border, and a capture that ends on that border has no box row.
        #[test]
        fn the_scrolled_box_top_is_the_row_under_its_border() {
            let printed = crate::sgr::plain_text(SCROLLED_ABOVE_336);
            let rows: Vec<&str> = printed.lines().collect();
            let border = rows
                .iter()
                .position(|row| row.starts_with("─── ↑"))
                .expect("the scrolled border");
            assert!(border > 0 && border + 1 < rows.len());
            assert_eq!(super::super::box_top(&rows), Some((border + 1, border)));
            assert_eq!(super::super::box_top(&rows[..=border]), None);
        }

        /// A scrolled border quoted in the transcript sits above the live box,
        /// and the fenced `❯` row below it stays the anchor: the live box's
        /// label and footer decide.
        #[test]
        fn a_scrolled_border_above_a_fenced_prompt_is_transcript() {
            const TRANSCRIBING: &str = include_str!(
                "../../tests/fixtures/harness-state/claude-voice-transcribing-2.1.332-120x41.txt"
            );
            let quote = format!("─── ↑ 2 more {}\n", "─".repeat(60));
            for (frame, want) in [
                (IDLE, Dictation::Clear),
                (TRANSCRIBING, Dictation::Transcribing),
            ] {
                assert_eq!(dictation(frame, ToolKind::Claude), want, "the control");
                let quoted = format!("{quote}{frame}");
                assert_eq!(dictation(&quoted, ToolKind::Claude), want);
            }
        }

        /// Only the measured spelling is a scrolled border.
        #[test]
        fn the_scroll_border_is_the_measured_spelling_only() {
            use super::super::claude_scroll_border;
            let rule = "─".repeat(60);
            assert!(claude_scroll_border(&format!("─── ↑ 4 more {rule}"), '↑'));
            assert!(claude_scroll_border(&format!("─── ↓ 12 more {rule}"), '↓'));
            for row in [
                format!("─── ↓ 4 more {rule}"),
                format!("─── ↑ more {rule}"),
                format!("─── ↑  more {rule}"),
                format!("─── ↑ 4 lines {rule}"),
                format!("─── ↑ 4 more {rule} x"),
                format!("── ↑ 4 more {rule}"),
                "─── ↑ 4 more ".to_owned(),
            ] {
                assert!(!claude_scroll_border(&row, '↑'), "{row}");
            }
        }

        #[test]
        fn a_footer_it_cannot_classify_is_unread() {
            assert_eq!(dictation("", ToolKind::Claude), Dictation::Unread);
            let no_border = IDLE.replace(MODE_ROW, "").replace('─', "");
            assert_eq!(dictation(&no_border, ToolKind::Claude), Dictation::Unread);
            let unknown_row = format!("{IDLE}  ⧉ In notes.md\n");
            assert_eq!(dictation(&unknown_row, ToolKind::Claude), Dictation::Unread);
            let no_mode_row = IDLE.replace(MODE_ROW, "  ? for shortcuts");
            assert_eq!(dictation(&no_mode_row, ToolKind::Claude), Dictation::Unread);
        }
    }

    /// PARITY: the two return paths no other pin reaches — claude's grammar
    /// with no bare prompt, codex's with fewer than two rows — for every tool.
    #[test]
    fn a_capture_with_no_frame_is_unknown_for_every_tool() {
        for tool in TOOLS {
            for capture in ["", "one row\n"] {
                assert_eq!(classify(capture, tool), HarnessState::Unknown, "{tool:?}");
            }
        }
    }

    #[test]
    fn a_live_codex_working_frame_is_busy() {
        let capture = include_str!("../../tests/fixtures/harness-state/codex-busy-280x40.txt");
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Busy);
    }

    #[test]
    fn codex_service_wait_requires_the_live_selection_and_vendor_copy() {
        let menu =
            include_str!("../../tests/fixtures/harness-state/codex-service-wait-0.170.0-80w.txt");
        assert_eq!(
            classify(menu, ToolKind::Codex),
            HarnessState::CodexServiceWait
        );
        for (evidence, replacement) in [
            ("› 1.", "  1."),
            (
                "Giving this request a little extra thought",
                "A different picker",
            ),
            ("If you'd rather not wait,", "If you want another action,"),
            ("3. Learn more", "2. Learn more"),
            ("2. Dismiss and keep waiting", "2. Learn more"),
        ] {
            assert!(menu.contains(evidence), "fixture evidence: {evidence}");
            let capture = menu.replace(evidence, replacement);
            assert_eq!(
                classify(&capture, ToolKind::Codex),
                HarnessState::Unknown,
                "{capture}"
            );
        }
    }

    #[test]
    fn a_live_codex_empty_input_frame_is_idle() {
        let capture = include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt");
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Idle);
    }

    // unknownframe: measured vendor frames (provenance beside the fixtures).
    macro_rules! unknownframe_capture {
        ($name:literal) => {
            include_str!(concat!(
                "../../tests/fixtures/harness-state/unknownframe/",
                $name
            ))
        };
    }

    fn unknownframe_prompt(rows: &[&str]) -> usize {
        rows.iter()
            .rposition(|row| row.trim() == "❯")
            .expect("measured empty composer")
    }

    #[test]
    fn unknownframe_measured_finished_frames_are_idle() {
        for frame in [
            unknownframe_capture!("A-idle-fullscreen-2.1.353-80x23.txt"),
            unknownframe_capture!("B-idle-classic-2.1.353-120x40.txt"),
            unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt"),
            unknownframe_capture!("A-B-idle-fullscreen-2.1.353-199x39.txt"),
            unknownframe_capture!("Anext-idle-fullscreen-2.1.354-80x23.txt"),
            unknownframe_capture!("Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt"),
            unknownframe_capture!("Anext-B-idle-fullscreen-2.1.354-199x39.txt"),
            unknownframe_capture!("Afoot-B-idle-classic-2.1.354-80x24.txt"),
            unknownframe_capture!("Anextfoot-B-idle-classic-2.1.354-80x24.txt"),
            unknownframe_capture!("Astatus-B-idle-classic-2.1.354-120x40.txt"),
        ] {
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Idle,
                "{frame}"
            );
            assert_eq!(
                super::classify_seat(frame, ToolKind::Claude, &super::Release::Unproven),
                HarnessState::Idle
            );
            assert!(!has_human_draft(frame, ToolKind::Claude));
            assert_eq!(
                super::dictation(frame, ToolKind::Claude),
                super::Dictation::Clear,
                "{frame}"
            );
            assert!(crate::watchdog::human_prompt_class(frame, "claude").is_none());
        }
    }

    #[test]
    fn unknownframe_measured_running_and_draft_frames_hold() {
        for frame in [
            unknownframe_capture!("A-B-busy-fullscreen-2.1.353-80x23.txt"),
            unknownframe_capture!("B-busy-classic-2.1.353-120x40.txt"),
            unknownframe_capture!("Anext-Bcut-busy-fullscreen-2.1.354-80x23.txt"),
        ] {
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Busy,
                "{frame}"
            );
        }
        for frame in [
            unknownframe_capture!("A-B-draft-fullscreen-2.1.353-199x39.txt"),
            unknownframe_capture!("B-draft-classic-2.1.353-120x40.txt"),
        ] {
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
            assert!(has_human_draft(frame, ToolKind::Claude), "{frame}");
        }
    }

    #[test]
    fn unknownframe_only_the_measured_counter_in_its_slot_is_furniture() {
        let frame = unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt");
        let rows: Vec<_> = frame.lines().collect();
        let prompt = unknownframe_prompt(&rows);
        let counter = rows[prompt - 2];
        assert_eq!(counter.trim(), "9% until auto-compact");
        let done = rows
            .iter()
            .copied()
            .find(|row| row.contains(" · done "))
            .expect("done row");
        let last = rows
            .iter()
            .rposition(|row| !row.trim().is_empty())
            .expect("footer");
        for changed in [
            frame.replace(done, "unrecognized output"),
            frame.replace(counter, "9% until auto-compact"),
            frame.replace(counter, &format!("{:>80}", counter.trim())),
            frame.replace(counter, &format!("{:>79}", counter.trim())),
            frame.replace(counter, &format!("{:>78}", "101% until auto-compact")),
            frame.replace(counter, &format!("{:>78}", "9% until auto-compaction")),
            frame.replace(counter, &format!("{counter}\n{counter}")),
            frame.replace(rows[last], &format!("{}\n{counter}", rows[last])),
            frame.replace(counter, &format!("{counter}\nother output")),
        ] {
            assert_ne!(changed, frame);
            assert_eq!(
                classify(&changed, ToolKind::Claude),
                HarnessState::Unknown,
                "{changed}"
            );
        }

        let classic = unknownframe_capture!("Afoot-B-idle-classic-2.1.354-80x24.txt");
        let counter = classic
            .lines()
            .find(|row| row.contains("until auto-compact"))
            .expect("counter");
        let mode = classic
            .lines()
            .find(|row| row.contains("bypass permissions on"))
            .expect("mode");
        for changed in [
            classic.replace(counter, &format!("{:>80}", counter.trim())),
            classic.replace(counter, &format!("{:>79}", counter.trim())),
            classic.replace(counter, &format!("{counter}\nextra footer")),
            classic.replace(counter, &format!("{counter}\n{counter}")),
        ] {
            assert_ne!(classic, changed);
            assert_eq!(
                classify(&changed, ToolKind::Claude),
                HarnessState::Unknown,
                "{changed}"
            );
        }
        // Between the box and the mode row it is a status line of the person.
        let status = classic
            .replace(counter, "")
            .replace(mode, &format!("{counter}\n{mode}"));
        assert_ne!(classic, status);
        assert_eq!(classify(&status, ToolKind::Claude), HarnessState::Idle);
        let hint = classic.replace(mode, "paste again to expand");
        assert_ne!(hint, classic);
        assert_eq!(
            super::dictation(&hint, ToolKind::Claude),
            super::Dictation::Unread
        );
    }

    #[test]
    fn unknownframe_the_title_is_only_the_measured_upper_fence() {
        let frame = unknownframe_capture!("B-idle-classic-2.1.353-120x40.txt");
        let rows: Vec<_> = frame.lines().collect();
        let at = unknownframe_prompt(&rows);
        let title = rows[at - 1];
        let lower = rows[at + 1];
        assert!(title.starts_with("────── ") && title.ends_with(" ─"));
        for changed in [
            frame.replace(title, &format!("─{title}")),
            frame.replace(title, title.strip_prefix('─').expect("leading rule")),
            frame.replace(title, &title.replacen(" ─", " x", 1)),
            frame.replace(lower, title),
            frame.replace(title, &format!("{title}\n{lower}")),
            frame.replace(title, &format!("{title}\nother output")),
            frame.replace(title, &format!("{title}\n\n")),
        ] {
            assert_ne!(frame, changed);
            assert_eq!(
                classify(&changed, ToolKind::Claude),
                HarnessState::Unknown,
                "{changed}"
            );
        }
        let cut = unknownframe_capture!("Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt");
        let rows: Vec<_> = cut.lines().collect();
        let title = rows[unknownframe_prompt(&rows) - 1];
        assert!(title.starts_with(' ') && title.ends_with("… ─"));
        for bad in [
            title.trim_start().to_owned(),
            title.replace("… ─", "x ─"),
            title.replace("… ─", "… x"),
        ] {
            let frame = cut.replace(title, &bad);
            assert_ne!(cut, frame);
            assert_eq!(
                classify(&frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
        }
    }

    // Derived from the measured account and organization copies. The unchanged
    // frames are the positive controls in watchdog's orgform tests.
    #[test]
    fn orgform_a_partial_or_busy_copy_notice_cannot_prove_rest() {
        for frame in [
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-ready.txt"),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-ready.txt"
            ),
        ] {
            let notice = frame.split_once("\n\n").expect("blank after the notice").0;
            let mode = frame
                .lines()
                .find(|line| line.starts_with("  ⏵⏵"))
                .expect("mode row");
            for (from, to) in [
                ("Copied to ", "Copied "),
                ("Copied to ", "Copied again to "),
                ("The original stays with", "The original with"),
                ("The original stays with", "The original still stays with"),
                ("∷ Copied", "  ∷ Copied"),
            ] {
                let changed = swap_once(frame, from, to);
                assert_ne!(
                    classify(&changed, ToolKind::Claude),
                    HarnessState::Idle,
                    "{changed}"
                );
            }
            for changed in [
                swap_once(
                    frame,
                    "Copied to userxxxxxxxxxxxxxxxxx@example.com",
                    "Copied to somebody",
                ),
                swap_once(frame, notice, &format!("{notice}\nordinary output")),
                swap_once(frame, mode, &format!("{mode} · esc to interrupt")),
            ] {
                assert_ne!(
                    classify(&changed, ToolKind::Claude),
                    HarnessState::Idle,
                    "{changed}"
                );
            }
            let busy = swap_once(frame, notice, &format!("{notice}\n✻ Thinking… (2s)"));
            assert_eq!(
                classify(&busy, ToolKind::Claude),
                HarnessState::Busy,
                "{busy}"
            );
        }
    }

    #[test]
    fn orgform_the_wrapped_copy_needs_a_login_and_exactly_two_spaces() {
        let frame =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-ready.txt");
        let missing_origin = swap_once(
            frame,
            "with userxxxxxxxxxxxxxxxxx@example.com.",
            "with somebody.",
        );
        assert_ne!(
            classify(&missing_origin, ToolKind::Claude),
            HarnessState::Idle
        );
        for indent in ["", " ", "   "] {
            let changed = swap_once(frame, "\n  Firm).", &format!("\n{indent}Firm)."));
            assert_ne!(
                classify(&changed, ToolKind::Claude),
                HarnessState::Idle,
                "{changed}"
            );
        }
    }

    #[test]
    fn orgform_a_copy_notice_needs_one_address_and_at_most_one_nonblank_organization() {
        assert!(super::claude_address("user@example.com"));
        assert!(super::claude_login("user@example.com"));
        assert!(super::claude_login(
            "user@example.com (Example Data Services Firm)"
        ));
        for cell in [
            "user@example.com ()",
            "user@example.com (  )",
            "user@example.com (A(B)",
            "user@example.com (A)B)",
        ] {
            assert!(!super::claude_login(cell), "{cell}");
        }
        for address in [
            "@example.com",
            "user@",
            "a@b@c",
            "a b@example.com",
            "user@exam ple.com",
        ] {
            assert!(!super::claude_address(address), "{address}");
            assert!(!super::claude_login(address), "{address}");
        }
    }

    #[test]
    fn orgform_the_measured_idle_compaction_still_proves_rest() {
        let frame = unknownframe_capture!("C-idle-live-classic-2.1.353-80x23.txt");
        assert_eq!(classify(frame, ToolKind::Claude), HarnessState::Idle);
    }

    #[test]
    fn unknownframe_compaction_proves_idle_only_for_the_complete_measured_notice() {
        for frame in [
            unknownframe_capture!("C-idle-live-classic-2.1.353-80x23.txt"),
            unknownframe_capture!("C-idle-live-fullscreen-2.1.354-80x23.txt"),
        ] {
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Idle,
                "{frame}"
            );
            let head = frame
                .lines()
                .find(|row| row.starts_with("∷ "))
                .expect("notice head");
            let tail = frame
                .lines()
                .find(|row| row.contains("\"idleCompaction\""))
                .expect("notice tail");
            let mode = frame
                .lines()
                .find(|row| row.contains("bypass permissions on"))
                .expect("mode");
            for changed in [
                frame.replace(head, ""),
                frame.replace(tail, ""),
                frame.replace("while idle", "while running"),
                frame.replace("false in settings.json", "true in settings.json"),
                frame.replace(tail, tail.trim_start()),
                frame.replace(tail, &format!("{tail}\nother output")),
            ] {
                assert_ne!(frame, changed);
                assert_eq!(
                    classify(&changed, ToolKind::Claude),
                    HarnessState::Unknown,
                    "{changed}"
                );
            }
            let running = frame.replace(mode, &format!("{} · esc to interrupt", mode.trim_end()));
            assert_ne!(classify(&running, ToolKind::Claude), HarnessState::Idle);

            // Compose the measured A+B geometry with the measured C notice.
            // All three can stand at once on a titled seat near auto-compaction.
            let combined = unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt");
            let box_rows: Vec<_> = combined.lines().collect();
            let at = unknownframe_prompt(&box_rows);
            let rows: Vec<_> = frame.lines().collect();
            let at_c = unknownframe_prompt(&rows);
            let all = format!(
                "{}\n{}",
                rows[..at_c - 1].join("\n"),
                box_rows[at - 2..].join("\n")
            );
            assert_eq!(
                classify(&all, ToolKind::Claude),
                HarnessState::Idle,
                "{all}"
            );
        }
    }

    #[test]
    fn unknownframe_the_titled_box_still_holds_for_dialog_background_and_voice() {
        let idle = unknownframe_capture!("B-idle-classic-2.1.353-120x40.txt");
        let rows: Vec<_> = idle.lines().collect();
        let title = rows[unknownframe_prompt(&rows) - 1];
        let voice = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-holding-2.1.332-120x41.txt"
        );
        let titled_voice = voice.replacen(&"─".repeat(120), title, 1);
        assert_ne!(voice, titled_voice);
        assert_eq!(
            super::dictation(&titled_voice, ToolKind::Claude),
            super::Dictation::Holding
        );
        assert_eq!(
            classify(&titled_voice, ToolKind::Claude),
            HarnessState::Busy
        );

        let dialog = include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-plain-80x24.txt");
        let below = format!("{}\n{dialog}", idle.trim_end());
        assert_eq!(classify(&below, ToolKind::Claude), HarnessState::Unknown);
        assert!(crate::watchdog::human_prompt_class(&below, "claude").is_some());

        let background = format!(
            "{}\n  main · ↓ to select\n  └ ◇ watching … 22m 01s\n",
            idle.trim_end()
        );
        assert_eq!(
            classify(&background, ToolKind::Claude),
            HarnessState::Unknown
        );
    }

    /// `frame` with the measured mode suffix of a running turn composed onto it.
    fn unknownframe_active(frame: &str) -> String {
        let mode = frame
            .lines()
            .rfind(|row| row.trim_start().starts_with('⏵'))
            .expect("mode row");
        let active = frame.replace(mode, &format!("{} · esc to interrupt", mode.trim_end()));
        assert_ne!(active, frame);
        active
    }

    /// Five measured idle frames that only the title or counter reading admits.
    const UNKNOWNFRAME_NEWLY_IDLE: [&str; 5] = [
        unknownframe_capture!("A-idle-fullscreen-2.1.353-80x23.txt"),
        unknownframe_capture!("B-idle-classic-2.1.353-120x40.txt"),
        unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt"),
        unknownframe_capture!("Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt"),
        unknownframe_capture!("Afoot-B-idle-classic-2.1.354-80x24.txt"),
    ];

    #[test]
    fn unknownframe_a_running_mode_row_refuses_every_newly_read_idle_frame() {
        for frame in UNKNOWNFRAME_NEWLY_IDLE {
            let active = unknownframe_active(frame);
            assert_eq!(
                classify(&active, ToolKind::Claude),
                HarnessState::Unknown,
                "{active}"
            );
        }
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_every_newly_read_dictation_start() {
        for frame in UNKNOWNFRAME_NEWLY_IDLE {
            let active = unknownframe_active(frame);
            assert_eq!(
                super::dictation_start_state(&active, ToolKind::Claude),
                HarnessState::Unknown,
                "{active}"
            );
        }
    }

    /// The vendor's own armed resume is an observation, not a proof of rest: the
    /// limit wake forgets it on one false read, so the mode row never hides it.
    #[test]
    fn unknownframe_the_armed_resume_is_seen_under_a_title_in_either_mode() {
        let frame = include_str!(
            "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
        );
        let mut rows: Vec<_> = frame.lines().map(str::to_owned).collect();
        let at = rows
            .iter()
            .rposition(|row| row.trim() == "❯")
            .expect("prompt");
        let width = rows[at + 1].trim_end().chars().count();
        let suffix = " Probe title words (Branch 2) ─";
        rows[at - 1] = format!("{}{suffix}", "─".repeat(width - suffix.chars().count()));
        let titled = rows.join("\n");
        for seen in [unknownframe_active(&titled), titled] {
            assert!(
                super::auto_continue_armed(&seen, ToolKind::Claude),
                "{seen}"
            );
        }
    }

    #[test]
    fn unknownframe_the_identity_of_a_titled_frame_is_read() {
        for frame in [
            unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt"),
            unknownframe_capture!("A-B-busy-fullscreen-2.1.353-80x23.txt"),
        ] {
            let identity = super::current_identity(frame, ToolKind::Claude);
            assert_eq!(identity.model.as_deref(), Some("Haiku 5.5"), "{frame}");
            assert_eq!(identity.effort.as_deref(), Some("medium"), "{frame}");
        }
    }

    #[test]
    fn unknownframe_the_transcribing_label_is_read_over_a_titled_box() {
        let voice = include_str!(
            "../../tests/fixtures/harness-state/claude-voice-transcribing-2.1.332-120x41.txt"
        );
        assert!(super::transcribing(voice));
        let rule = voice
            .lines()
            .map(str::trim_end)
            .find(|row| super::claude_border(row))
            .expect("upper rule");
        let suffix = " Probe title words (Branch 2) ─";
        let title = format!(
            "{}{suffix}",
            "─".repeat(rule.chars().count() - suffix.chars().count())
        );
        let titled = voice.replacen(rule, &title, 1);
        assert_ne!(titled, voice);
        assert!(super::transcribing(&titled), "{titled}");
    }

    #[test]
    fn unknownframe_a_malformed_scroll_row_is_no_title() {
        let frame = unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt");
        let rows: Vec<_> = frame.lines().collect();
        let title = rows[unknownframe_prompt(&rows) - 1];
        let scroll = unknownframe_capture!("B-scrolled-above-fullscreen-2.1.353-80x24.txt")
            .lines()
            .find(|row| row.starts_with("─── ↑ 8 more "))
            .expect("scroll");
        let changed = frame.replace(title, &scroll.replacen('8', "x", 1));
        assert_ne!(changed, frame);
        assert_eq!(
            classify(&changed, ToolKind::Claude),
            HarnessState::Unknown,
            "{changed}"
        );
    }

    #[test]
    fn unknownframe_a_tab_in_the_notice_indentation_proves_nothing() {
        let frame = unknownframe_capture!("C-idle-live-fullscreen-2.1.354-80x23.txt");
        let tail = frame
            .lines()
            .find(|row| row.contains("\"idleCompaction\""))
            .expect("notice tail");
        let changed = frame.replace(tail, &format!("  \t{}", tail.trim_start()));
        assert_ne!(changed, frame);
        assert_eq!(
            classify(&changed, ToolKind::Claude),
            HarnessState::Unknown,
            "{changed}"
        );
    }

    /// The running mode row refuses the notice wherever its prompt is found.
    #[test]
    fn unknownframe_an_indented_prompt_hides_no_running_mode_from_the_notice() {
        let frame = unknownframe_capture!("C-idle-live-fullscreen-2.1.354-80x23.txt");
        let active = unknownframe_active(frame).replace('❯', " ❯");
        assert!(active.lines().any(|row| row.trim() == "❯"), "{active}");
        assert_eq!(
            classify(&active, ToolKind::Claude),
            HarnessState::Unknown,
            "{active}"
        );
    }

    #[test]
    fn unknownframe_a_counter_with_a_leading_zero_is_no_counter() {
        let frame = unknownframe_capture!("A-B-idle-fullscreen-2.1.353-80x23.txt");
        let rows: Vec<_> = frame.lines().collect();
        let counter = rows[unknownframe_prompt(&rows) - 2];
        for malformed in ["09% until auto-compact", "00% until auto-compact"] {
            let changed = frame.replace(counter, &format!("{malformed:>78}"));
            assert_ne!(changed, frame);
            assert_eq!(
                classify(&changed, ToolKind::Claude),
                HarnessState::Unknown,
                "{changed}"
            );
        }
    }

    #[test]
    fn unknownframe_a_counter_without_a_blank_before_it_is_no_counter() {
        // Every measured counter is padded to its place. In a box so narrow that
        // the bare text ends two cells before the edge, no frame was measured.
        let counter = "9% until auto-compact";
        let rule = |cells: usize| "─".repeat(cells);
        assert!(!super::claude_counter(counter, &rule(counter.len() + 2)));
        assert!(super::claude_counter(
            &format!(" {counter}"),
            &rule(counter.len() + 3)
        ));
    }

    macro_rules! clearhint_capture {
        ($name:literal) => {
            include_str!(concat!(
                "../../tests/fixtures/harness-state/clearhint/",
                $name
            ))
        };
    }

    /// Claude Code 2.1.354 on an idle seat, 80 columns: the hint row is the last
    /// row, under the mode row (`clearhint/README.md`).
    const CLEARHINT_IDLE: &str = clearhint_capture!("H-idle-classic-2.1.354-80cols.txt");
    const CLEARHINT_ROW: &str = "new task? /clear to save 173.4k tokens";

    /// Texts that only resemble the hint, one difference each.
    const CLEARHINT_NEAR_MISSES: [&str; 19] = [
        "new task? /clear to save 173.4k token",
        "New task? /clear to save 173.4k tokens",
        "new task? /clear to save 173.4K tokens",
        "new task? /clear to save 173.4G tokens",
        "new task? /clear to save 173.44k tokens",
        "new task? /clear to save 0173.4k tokens",
        "new task? /clear to save 1234.5k tokens",
        "new task? /clear to save .4k tokens",
        "new task? /clear to save 173.k tokens",
        "new task? /clear to save 173.4 tokens",
        "new task? /clear to save k tokens",
        "new task? /clear to save  tokens",
        "new task?  /clear to save 173.4k tokens",
        "new task? /clear to save 173,4k tokens",
        "new task? /clear to save 173.4k tokens!",
        "new task? /clear to save 173.4k tokens now",
        "new task? /clear to compact 173.4k tokens",
        "run /clear to save 173.4k tokens",
        "new task? /clear to save 173.4k tokens · /compact",
    ];

    /// [`CLEARHINT_IDLE`] with its measured hint row replaced by `row`.
    fn clearhint_with(row: &str) -> String {
        let measured = CLEARHINT_IDLE
            .lines()
            .rfind(|line| line.contains("/clear to save"))
            .expect("measured hint row");
        assert_eq!(measured.trim(), CLEARHINT_ROW);
        CLEARHINT_IDLE.replace(measured, row)
    }

    #[test]
    fn clearhint_the_measured_hint_under_the_mode_row_reads_idle() {
        let bare = clearhint_with("");
        assert_eq!(
            classify(&bare, ToolKind::Claude),
            HarnessState::Idle,
            "{bare}"
        );
        assert_eq!(
            classify(CLEARHINT_IDLE, ToolKind::Claude),
            HarnessState::Idle,
            "{CLEARHINT_IDLE}"
        );
        assert!(!has_human_draft(CLEARHINT_IDLE, ToolKind::Claude));
        let identity = super::current_identity(CLEARHINT_IDLE, ToolKind::Claude);
        assert_eq!(identity.model.as_deref(), Some("Opus 5.5"));
        assert_eq!(identity.effort.as_deref(), Some("medium"));
        assert!(!super::auto_continue_armed(
            CLEARHINT_IDLE,
            ToolKind::Claude
        ));
    }

    #[test]
    fn clearhint_only_the_measured_hint_in_its_slot_is_furniture() {
        let rows: Vec<_> = CLEARHINT_IDLE.lines().collect();
        let prompt = unknownframe_prompt(&rows);
        let mut changed = Vec::new();
        for text in CLEARHINT_NEAR_MISSES {
            changed.push(clearhint_with(&format!("{text:>78}")));
        }
        for width in [0, 76, 77, 79, 80] {
            changed.push(clearhint_with(&format!("{CLEARHINT_ROW:>width$}")));
        }
        changed.push(CLEARHINT_IDLE.replace(CLEARHINT_ROW, &format!("{CLEARHINT_ROW}\nx")));
        let doubled = format!("{CLEARHINT_ROW:>78}\n{CLEARHINT_ROW:>78}");
        changed.push(clearhint_with(&doubled));
        // Between the box and the mode row it is a status line of the person.
        let mode = rows[prompt + 3];
        assert!(mode.trim_start().starts_with('⏵'));
        let before_mode = format!("{CLEARHINT_ROW:>78}\n{mode}");
        let status = clearhint_with("").replace(mode, &before_mode);
        assert_eq!(classify(&status, ToolKind::Claude), HarnessState::Idle);
        let counter = format!("{:>78}", "9% until auto-compact");
        let hint_row = format!("{CLEARHINT_ROW:>78}");
        let (head, box_rows) = (&rows[..prompt - 1], &rows[prompt - 1..prompt + 4]);
        // One blank row between the hint and the rule was never measured.
        let apart: Vec<_> = head
            .iter()
            .chain(&[hint_row.as_str(), ""])
            .chain(box_rows)
            .copied()
            .collect();
        changed.push(apart.join("\n"));
        let both: Vec<_> = head
            .iter()
            .copied()
            .chain([counter.as_str()])
            .chain(rows[prompt - 1..].iter().copied())
            .collect();
        changed.push(both.join("\n"));
        for frame in &changed {
            assert_ne!(frame, CLEARHINT_IDLE);
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
        }
    }

    /// The hint is furniture only: with it kept, a running mode row, a spinner and
    /// a row the grammar does not know say what they said without it.
    #[test]
    fn clearhint_a_valid_hint_hides_no_running_turn_and_no_unknown_row() {
        let done = CLEARHINT_IDLE
            .lines()
            .find(|row| row.contains(" · done "))
            .expect("done row");
        let mode = CLEARHINT_IDLE
            .lines()
            .rfind(|row| row.trim_start().starts_with('⏵'))
            .expect("mode row");
        let active = unknownframe_active(CLEARHINT_IDLE);
        let spinner = "✢ Computing… (1s · ↓ 3 tokens)";
        let unread = [
            active.clone(),
            CLEARHINT_IDLE.replace(done, "unrecognized output"),
            CLEARHINT_IDLE.replace(mode, &format!("{mode}\n  unrecognized footer")),
        ];
        for frame in &unread {
            assert!(frame.contains(CLEARHINT_ROW), "{frame}");
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
            assert_eq!(
                super::dictation_start_state(frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
        }
        assert_eq!(
            super::dictation_start_state(CLEARHINT_IDLE, ToolKind::Claude),
            HarnessState::Idle
        );
        for frame in [
            CLEARHINT_IDLE.replace(done, spinner),
            active.replace(done, spinner),
        ] {
            assert!(frame.contains(CLEARHINT_ROW), "{frame}");
            assert_eq!(
                classify(&frame, ToolKind::Claude),
                HarnessState::Busy,
                "{frame}"
            );
        }
    }

    // clearhint above the box: raw fullscreen captures (`clearhint/README.md`).
    const CLEARHINT_ABOVE: [&str; 3] = [
        clearhint_capture!("above-idle-fullscreen-2.1.354-80x24.esc"),
        clearhint_capture!("above-idle-fullscreen-2.1.354-120x40.esc"),
        clearhint_capture!("above-idle-fullscreen-2.1.357-80x24.esc"),
    ];
    const CLEARHINT_ABOVE_DRAFT: &str =
        clearhint_capture!("above-draft-fullscreen-2.1.354-80x24.esc");
    const CLEARHINT_ABOVE_SHELL_MODE: &str =
        clearhint_capture!("above-shellmode-fullscreen-2.1.354-120x40.esc");
    const CLEARHINT_ABOVE_SHELL_RUNNING: &str =
        clearhint_capture!("above-shell-running-fullscreen-2.1.354-80x24.esc");

    /// The index of the row directly above the upper rule of the box of `rows`.
    fn clearhint_slot(rows: &[&str]) -> usize {
        rows.iter()
            .rposition(|row| row.starts_with(['❯', '!']))
            .expect("prompt")
            - 2
    }

    /// `text` right-aligned at the box of `frame`, two cells before its edge.
    fn clearhint_aligned(frame: &str, text: &str) -> String {
        let rows: Vec<_> = frame.lines().collect();
        // The lower rule: the upper one may carry a title.
        let rule = rows[clearhint_slot(&rows) + 3].trim_end();
        assert!(super::claude_border(rule), "{rule}");
        format!("{text:>width$}", width = rule.chars().count() - 2)
    }

    /// `frame` with `row` in the slot directly above its upper rule, where the
    /// frame has a blank row or the measured hint.
    fn clearhint_above_with(frame: &str, row: &str) -> String {
        let mut rows: Vec<_> = frame.lines().collect();
        let slot = clearhint_slot(&rows);
        assert!(
            ["", CLEARHINT_ROW].contains(&rows[slot].trim()),
            "{}",
            rows[slot]
        );
        rows[slot] = row;
        rows.join("\n")
    }

    /// `frame` without the hint above its box, and with it.
    fn clearhint_above_pair(frame: &str) -> [String; 2] {
        let hint = clearhint_aligned(frame, CLEARHINT_ROW);
        [
            clearhint_above_with(frame, ""),
            clearhint_above_with(frame, &hint),
        ]
    }

    /// The printed first capture of [`CLEARHINT_ABOVE`] and its finished row.
    fn clearhint_above_idle() -> (String, String) {
        let frame = crate::sgr::plain_text(CLEARHINT_ABOVE[0]);
        let done = frame
            .lines()
            .find(|row| row.contains(" · done "))
            .expect("done row")
            .to_owned();
        (frame, done)
    }

    #[test]
    fn clearhint_the_measured_hint_above_the_box_reads_idle() {
        for capture in CLEARHINT_ABOVE {
            let frame = crate::sgr::plain_text(capture);
            let [bare, composed] = clearhint_above_pair(&frame);
            assert_eq!(composed, frame.trim_end_matches('\n'), "the measured slot");
            assert_eq!(
                classify(&bare, ToolKind::Claude),
                HarnessState::Idle,
                "{bare}"
            );
            assert_eq!(
                classify(&frame, ToolKind::Claude),
                HarnessState::Idle,
                "{frame}"
            );
            assert!(!has_human_draft(&frame, ToolKind::Claude));
            assert_eq!(
                super::dictation(&frame, ToolKind::Claude),
                super::Dictation::Clear
            );
            assert!(crate::watchdog::human_prompt_class(&frame, "claude").is_none());
        }
    }

    #[test]
    fn clearhint_above_a_draft_or_the_shell_mode_never_reads_idle() {
        for (capture, draft) in [
            (CLEARHINT_ABOVE_DRAFT, true),
            (CLEARHINT_ABOVE_SHELL_MODE, false),
        ] {
            let frame = crate::sgr::plain_text(capture);
            assert!(frame.contains(CLEARHINT_ROW), "{frame}");
            for frame in clearhint_above_pair(&frame) {
                assert_eq!(
                    classify(&frame, ToolKind::Claude),
                    HarnessState::Unknown,
                    "{frame}"
                );
                assert_eq!(has_human_draft(&frame, ToolKind::Claude), draft, "{frame}");
            }
        }
    }

    // The vendor removes the hint in a running turn and in its /model dialog, and
    // no usage limit was provoked: these frames are SYNTHETIC, measured frames
    // with the measured hint row composed into them.
    #[test]
    fn clearhint_above_leaves_every_other_verdict_as_it_is_without_the_hint() {
        let (idle, done) = clearhint_above_idle();
        let spinner = "✢ Computing… (1s · ↓ 3 tokens)";
        let running = idle.replace(&done, spinner);
        let dialog = include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-plain-80x24.txt");
        let title = " Probe title words ─";
        let rule = "─".repeat(80);
        let titled = idle.replacen(
            &rule,
            &format!("{}{title}", "─".repeat(80 - title.chars().count())),
            1,
        );
        assert_ne!(titled, idle);
        let quoted = idle.replace("❯ hello", &format!("❯ {CLEARHINT_ROW}"));
        assert_ne!(quoted, idle);
        for (frame, verdict) in [
            (titled, HarnessState::Idle),
            (quoted, HarnessState::Idle),
            (unknownframe_active(&running), HarnessState::Busy),
            (running, HarnessState::Busy),
            (
                idle.replace(&done, "unrecognized output"),
                HarnessState::Unknown,
            ),
            (
                idle.replace(&done, &format!("  {CLEARHINT_ROW}")),
                HarnessState::Unknown,
            ),
        ] {
            for frame in clearhint_above_pair(&frame) {
                assert_eq!(classify(&frame, ToolKind::Claude), verdict, "{frame}");
            }
        }
        for frame in clearhint_above_pair(&idle) {
            let below = format!("{}\n{dialog}", frame.trim_end());
            assert_eq!(
                classify(&below, ToolKind::Claude),
                HarnessState::Unknown,
                "{below}"
            );
            assert!(crate::watchdog::human_prompt_class(&below, "claude").is_some());
        }
    }

    /// SYNTHETIC like the frames above: two measured usage-limit frames. The
    /// first reads Idle by its finished row with or without the hint; the limit
    /// itself is what the watchdog readers prove.
    #[test]
    fn clearhint_above_leaves_a_usage_limit_as_it_is_without_the_hint() {
        use crate::watchdog::{LimitStanding, limit_footer_idle, limit_standing};
        let limited =
            include_str!("../../tests/fixtures/harness-state/claude-limit-2.1.296-180x50.txt");
        let answered = include_str!(
            "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
        );
        for frame in clearhint_above_pair(limited) {
            assert_eq!(
                limit_standing(&frame, "claude"),
                LimitStanding::Stands,
                "{frame}"
            );
            assert_eq!(
                classify(&frame, ToolKind::Claude),
                HarnessState::Idle,
                "{frame}"
            );
            assert!(super::auto_continue_armed(&frame, ToolKind::Claude));
        }
        for frame in clearhint_above_pair(answered) {
            assert_eq!(
                classify(&frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
            assert!(limit_footer_idle(&frame, "claude"), "{frame}");
        }
    }

    /// The hint decides nothing about a running background shell: whatever the
    /// frame reads without the hint, it reads with it. The verdict itself is not
    /// pinned here (`clearhint/README.md`).
    #[test]
    fn clearhint_above_a_running_shell_reads_like_the_frame_without_the_hint() {
        let frame = crate::sgr::plain_text(CLEARHINT_ABOVE_SHELL_RUNNING);
        assert!(frame.contains(" · 1 shell · "), "{frame}");
        let [bare, hinted] = clearhint_above_pair(&frame);
        assert_eq!(hinted, frame.trim_end_matches('\n'), "the measured slot");
        assert_eq!(
            classify(&hinted, ToolKind::Claude),
            classify(&bare, ToolKind::Claude),
            "{hinted}"
        );
    }

    /// A mode row that offers to interrupt a turn proves no rest where only the
    /// hint reading admits the box ([`super::claude_rest_refused`]).
    #[test]
    fn clearhint_above_a_running_mode_row_proves_no_rest() {
        let (idle, _) = clearhint_above_idle();
        let active = unknownframe_active(&idle);
        assert!(active.contains(CLEARHINT_ROW), "{active}");
        assert_eq!(
            classify(&active, ToolKind::Claude),
            HarnessState::Unknown,
            "{active}"
        );
    }

    #[test]
    fn clearhint_above_only_the_measured_hint_in_its_slot_is_furniture() {
        let (idle, done) = clearhint_above_idle();
        let hint = clearhint_aligned(&idle, CLEARHINT_ROW);
        let counter = clearhint_aligned(&idle, "9% until auto-compact");
        let mut changed: Vec<_> = CLEARHINT_NEAR_MISSES
            .iter()
            .map(|text| clearhint_above_with(&idle, &clearhint_aligned(&idle, text)))
            .collect();
        for width in [0, 76, 77, 79, 80] {
            changed.push(clearhint_above_with(
                &idle,
                &format!("{CLEARHINT_ROW:>width$}"),
            ));
        }
        for rows in [
            format!("{hint}\n"),
            format!("{hint}\nother output"),
            format!("{hint}\n{hint}"),
            format!("{counter}\n{hint}"),
            format!("{hint}\n{counter}"),
        ] {
            changed.push(clearhint_above_with(&idle, &rows));
        }
        for row in [&hint, &counter] {
            changed.push(format!("{}\n{row}", idle.trim_end()));
        }
        // The aligned words as the newest transcript row, with a blank slot.
        changed.push(clearhint_above_with(
            &idle.replace(&done, &format!("{done}\n{hint}")),
            "",
        ));
        for frame in &changed {
            assert_ne!(frame, &idle);
            assert_eq!(
                classify(frame, ToolKind::Claude),
                HarnessState::Unknown,
                "{frame}"
            );
        }
    }

    #[test]
    fn clearhint_the_count_and_the_slot_have_their_measured_shape() {
        for count in ["173.4k", "171.1k", "12k", "1.2M", "5M", "999", "0", "0.5M"] {
            assert!(super::claude_token_count(count), "{count}");
        }
        for count in [
            "", "k", "M", "1000", "1000k", "01", "00k", "1.5", "1.k", ".5k", "1.25k", "1.2m",
            "1 k", "-1k", "1,2k", "1.2.3k", "1.2kk", "kM", "+1k",
        ] {
            assert!(!super::claude_token_count(count), "{count}");
        }
        let hint = |count: &str| format!("new task? /clear to save {count} tokens");
        let rule = |cells: usize| "─".repeat(cells);
        assert!(super::claude_clear_hint(
            &format!(" {}", hint("9k")),
            &rule(hint("9k").len() + 3)
        ));
        assert!(!super::claude_clear_hint(
            &hint("9k"),
            &rule(hint("9k").len() + 2)
        ));
        for cells in [hint("9k").len() + 2, hint("9k").len() + 4] {
            assert!(!super::claude_clear_hint(
                &format!(" {}", hint("9k")),
                &rule(cells)
            ));
        }
        assert!(!super::claude_clear_hint(
            &format!(" {}", hint("1000k")),
            &rule(hint("1000k").len() + 3)
        ));
    }

    #[test]
    fn unknownframe_title_width_uses_measured_cells_and_refuses_unproved_widths() {
        for (frame, expected) in [
            (
                unknownframe_capture!("B-wide-glyphs-classic-2.1.354-120x40.txt"),
                HarnessState::Idle,
            ),
            (
                unknownframe_capture!("wide-symbols-1of2-fullscreen-2.1.354-160x40.txt"),
                HarnessState::Idle,
            ),
            (
                unknownframe_capture!("wide-symbols-2of2-fullscreen-2.1.354-160x40.txt"),
                HarnessState::Idle,
            ),
            (
                unknownframe_capture!("text-symbols-fullscreen-2.1.354-160x40.txt"),
                HarnessState::Idle,
            ),
            (
                unknownframe_capture!("vs16-warning-fullscreen-2.1.354-160x40.txt"),
                HarnessState::Unknown,
            ),
            (
                unknownframe_capture!("zwj-sequence-fullscreen-2.1.354-160x40.txt"),
                HarnessState::Unknown,
            ),
            (
                unknownframe_capture!("narrow-pictographs-fullscreen-2.1.354-160x40.txt"),
                HarnessState::Unknown,
            ),
        ] {
            // These are startup captures. Use their exact box with a measured
            // finished row so the title, not startup notices, decides the test.
            let rows: Vec<_> = frame.lines().collect();
            let at = unknownframe_prompt(&rows);
            let finished = format!(
                "✻ Brewed for 0s · done 4:48 PM\n{}",
                rows[at - 1..].join("\n")
            );
            assert_eq!(
                classify(&finished, ToolKind::Claude),
                expected,
                "{finished}"
            );
        }
    }

    #[test]
    fn a_live_claude_spinner_frame_is_busy() {
        let capture = include_str!("../../tests/fixtures/harness-state/claude-busy-280x40.txt");
        assert_eq!(classify(capture, ToolKind::Claude), HarnessState::Busy);
    }

    #[test]
    fn a_live_claude_done_frame_is_idle() {
        let capture = include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        assert_eq!(classify(capture, ToolKind::Claude), HarnessState::Idle);
    }

    #[test]
    fn a_second_live_claude_spinner_grammar_is_busy() {
        let capture = include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt");
        assert_eq!(classify(capture, ToolKind::Claude), HarnessState::Busy);
    }

    /// Live capture 2026-09-14 from pane `%0` (session `aedev`, Claude Code
    /// 2.1.270) with `capture-pane -p -J -S -40 -E -`; only the transcript
    /// above the frame is redacted. The tip line carries the live bytes
    /// `e2 8e bf 20 c2 a0` (`⎿`, space, NBSP) that the frozen ASCII-space
    /// fixtures cannot, and shadows the spinner line above it.
    #[test]
    fn a_live_claude_busy_frame_with_an_nbsp_tip_is_busy() {
        let capture =
            include_str!("../../tests/fixtures/harness-state/claude-busy-nbsp-tip-101x41.txt");
        assert_eq!(classify(capture, ToolKind::Claude), HarnessState::Busy);
    }

    #[test]
    fn clean_lines_normalizes_an_interior_nbsp_for_the_whole_line() {
        let lines = clean_lines("  ⎿\u{a0}Tip: use\u{a0}/btw  \nplain line\n");
        assert_eq!(lines[0], "⎿ Tip: use /btw");
        assert_eq!(lines[1], "plain line");
    }

    /// The 2.1.317 footer, as measured: four-space indent, a capital `Esc` and
    /// the `/usage-credits` clause; the same row quoted above the box is not it.
    #[test]
    fn the_2_1_317_auto_continue_footer_reads_armed() {
        use super::auto_continue_armed;
        let rule = "─".repeat(40);
        let frame = |above: &str, below: &str| {
            format!(
                "{above}{rule}\n❯ \n{rule}\n  ⚠ Usage limit reached · limit resets 12am\n{below}  🧠 Opus 5.5 (high)  📁 work  $0.00  7d 100%\n  ⏵⏵ auto mode on (shift+tab to cycle)\n"
            )
        };
        let row = "    Continuing automatically at 12am · Esc to cancel · /usage-credits to continue now  \n";
        assert!(auto_continue_armed(&frame("", row), ToolKind::Claude));
        assert!(!auto_continue_armed(&frame(row, ""), ToolKind::Claude));
        assert!(!auto_continue_armed(&frame("", row), ToolKind::Codex));
        // A quoted rule and armed row at the end of the transcript, with only
        // footer-shaped rows after it and no box read, is not armed.
        let quoted = format!("output\n{rule}\n{row}  🧠 Opus 5.5 (high)\n  ⏵⏵ auto mode on\n");
        assert!(!auto_continue_armed(&quoted, ToolKind::Claude));
        // A status line of the person between the box and the mode row hides
        // nothing. A row below the mode row means that the frame is not read.
        let foreign = frame("", &format!("{row}  a status line\n"));
        assert!(auto_continue_armed(&foreign, ToolKind::Claude));
        let below = format!("{}  some agent output\n", frame("", row));
        assert!(!auto_continue_armed(&below, ToolKind::Claude));
    }

    #[test]
    fn a_resumed_live_claude_done_frame_is_idle() {
        let capture =
            include_str!("../../tests/fixtures/harness-state/claude-resumed-idle-149x37.txt");
        assert_eq!(classify(capture, ToolKind::Claude), HarnessState::Idle);
    }

    // Claude Code 2.1.358 after a cut and resume. Plain transcript tails only.
    // The prompts are neutral and the wide status line is masked.
    const CUT_RESULT: &str = concat!(
        "⏺ Bash(sleep 90)\n  ⎿ \u{a0}Error: Exit code 137\n\n\n",
        "     This command was cut off: it was killed while Claude Code was shutting down, ",
        "so any exit code comes from the kill, not from the command. It will not be rerun ",
        "automatically and may be half done.\n",
        "     Check what it completed before you continue or rerun it. If it could have ",
        "brought the machine down, for example by using too much memory, do the work another way."
    );
    const CUT_ONE: &str = "  Ran 1 shell command · 1 failed";
    const CUT_TWO: &str = "  Ran 2 shell commands · 1 failed";

    fn cutidle_frame(width: usize, output: &str) -> String {
        let rule = "─".repeat(width);
        let mode = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";
        if width == 200 {
            return format!(
                "❯ Run the wait.\n\n{output}\n\n{rule}\n❯\u{a0}\n{rule}\n  🧠 Sonnet 5.6 (low)  📁 work\n{mode}\n"
            );
        }
        let (gap, footer) = if width == 40 {
            ("\n".repeat(9), "  ⏵⏵ bypass permissions on · ← for ag…")
        } else {
            (
                "\n".repeat(11),
                "  ⏵⏵ bypass permissions on (shift+tab to cycle) · ← for agents",
            )
        };
        let effort = format!("{:>size$}", "◐ medium · /effort", size = width - 2);
        format!("❯ Run the wait.\n\n{output}{gap}{effort}\n{rule}\n❯\u{a0} \n{rule}\n{footer}\n")
    }

    fn cutidle_state(frame: &str) -> HarnessState {
        classify(frame, ToolKind::Claude)
    }

    #[test]
    fn cutidle_the_complete_shutdown_result_above_an_empty_box_is_idle() {
        let frame = cutidle_frame(200, CUT_RESULT);
        assert!(gate(&frame));
        assert_eq!(cutidle_state(&frame), HarnessState::Idle);
    }

    #[test]
    fn cutidle_the_folded_failure_after_resume_is_idle() {
        for width in [80, 40] {
            // One and two measured. Twelve exercises the plural rule.
            for row in [CUT_ONE, CUT_TWO, "  Ran 12 shell commands · 1 failed"] {
                let frame = cutidle_frame(width, row);
                assert!(gate(&frame));
                assert_eq!(cutidle_state(&frame), HarnessState::Idle, "{frame}");
            }
        }
    }

    #[test]
    fn cutidle_a_live_turn_or_an_occupied_box_overrides_the_result() {
        for (width, result) in [(200, CUT_RESULT), (80, CUT_ONE), (40, CUT_TWO)] {
            let frame = cutidle_frame(width, result);
            let active = swap_once(&frame, result, &format!("{result}\n\n✻ Sprouting… "));
            assert_eq!(cutidle_state(&active), HarnessState::Busy);
            let footer = frame.lines().last().expect("a mode");
            let offer = "  ⏵⏵ bypass permissions on · esc to interrupt";
            for screen in [
                swap_once(&frame, footer, offer),
                swap_once(&frame, footer, "  ⏵⏵ bypass permissions on · esc to i…"),
                swap_once(&frame, footer, &format!("  esc to interrupt\n{footer}")),
                swap_once(&frame, "❯\u{a0}", "❯\u{a0}half a sentence"),
                swap_once(&frame, "❯\u{a0}", "❯\u{a0}\na wrapped draft"),
                swap_once(&frame, "❯\u{a0}", "Allow this command?\n❯ 1. Yes\n  2. No"),
            ] {
                assert_eq!(cutidle_state(&screen), HarnessState::Unknown, "{screen}");
            }
        }
    }

    #[test]
    fn cutidle_a_quote_or_an_incomplete_tool_result_does_not_prove_rest() {
        let frame = cutidle_frame(200, CUT_RESULT);
        let (_, notice) = CUT_RESULT.split_once("\n\n\n").expect("the notice");
        let exit = "  ⎿ \u{a0}Error: Exit code 137";
        for screen in [
            swap_once(&frame, CUT_RESULT, &format!("❯ {}", notice.trim_start())),
            swap_once(&frame, CUT_RESULT, &format!("⏺ Bash(echo)\n  ⎿  {notice}")),
            swap_once(&frame, exit, "  An excerpt follows:"),
            swap_once(&frame, CUT_RESULT, notice),
            swap_once(&frame, "was cut off", "was interrupted"),
            swap_once(&frame, "another way.", "another…"),
            swap_once(&frame, "another way.", "another way.\n\n⏺ More output."),
            swap_once(&frame, CUT_RESULT, &format!("{CUT_RESULT}\n\n❯ Go on.")),
            swap_once(&frame, CUT_RESULT, &format!("{CUT_RESULT}\n\n⏺ Bash(true)")),
        ] {
            assert!(gate(&screen));
            assert_eq!(cutidle_state(&screen), HarnessState::Unknown, "{screen}");
        }
    }

    #[test]
    fn cutidle_a_request_alone_or_a_lookalike_summary_stays_unknown() {
        for row in [
            "",
            "❯ Ran 1 shell command · 1 failed",
            "❯ Go on.\n  Ran 1 shell command · 1 failed",
            "  ⎿  Ran 1 shell command · 1 failed",
            "   Ran 1 shell command · 1 failed",
            "  Ran x shell commands · 1 failed",
            "  Ran 0 shell commands · 1 failed",
            "  Ran 1 shell commands · 1 failed",
            "  Ran 2 shell command · 1 failed",
            "  Ran 2 shell commands · 2 failed",
            "  Ran 1 shell command · 1 failed yesterday",
            "  Ran 1 shell command · 1 failed\n\n❯ Go on.",
        ] {
            let frame = cutidle_frame(80, row);
            assert!(gate(&frame));
            assert_eq!(cutidle_state(&frame), HarnessState::Unknown, "{frame}");
        }
    }

    const COMPACTED: &str =
        include_str!("../../tests/fixtures/harness-state/claude-compacted-2.1.280.txt");
    const ROW: &str = "⎿  Compacted (ctrl+o to see full summary)";

    /// `frame` with its one exact `needle` replaced once.
    fn swap_once(frame: &str, needle: &str, with: &str) -> String {
        assert_eq!(frame.matches(needle).count(), 1, "one needle: {needle}");
        frame.replacen(needle, with, 1)
    }

    /// SYNTHETIC: the frame's one manual `⏸` footer row swapped once for this
    /// module's bypass footer.
    fn bypass(frame: &str) -> String {
        let manual: Vec<&str> = frame
            .lines()
            .filter(|row| row.trim_start().starts_with('⏸'))
            .collect();
        assert_eq!(manual.len(), 1, "exactly one manual footer row");
        swap_once(frame, manual[0], "  ⏵⏵ bypass permissions on")
    }

    /// The premise: a valid input frame around the bare prompt.
    fn gate(frame: &str) -> bool {
        read_frame(frame, ToolKind::Claude).is_some()
    }

    // Claude Code 2.1.358, tmux plain captures after /compact. Directory,
    // project and spend cells masked in place. Keep physical blanks and NBSP.
    const FEW: &str =
        include_str!("../../tests/fixtures/harness-state/claude-compactrows-few-80.txt");
    const PLAIN: &str =
        include_str!("../../tests/fixtures/harness-state/claude-compactrows-small-80.txt");
    const FIRST: &str = "  ⎿ \u{a0}Compacted (ctrl+o to see full summary)";
    const FILE_ROW: &str = "  ⎿ \u{a0}Referenced file short3.md";
    const SKILL_ROW: &str = "  ⎿ \u{a0}Skills restored (caveman)";

    fn compactrows_idle(screen: &str, nearest: &str) {
        let reading = read_frame(screen, ToolKind::Claude).expect("a Claude box");
        assert_eq!(reading.current.as_deref(), Some(nearest), "{screen}");
        assert_eq!(reading.state, HarnessState::Idle, "{screen}");
        assert_eq!(
            classify(screen, ToolKind::Claude),
            HarnessState::Idle,
            "{screen}"
        );
    }

    #[test]
    fn compactrows_the_nearest_row_survives_the_restored_files_and_skills() {
        for (screen, nearest) in [
            (FEW, "⎿  Referenced file short1.md"),
            (
                include_str!("../../tests/fixtures/harness-state/claude-compactrows-files-80.txt"),
                "⎿  Skills restored (caveman)",
            ),
            (
                include_str!("../../tests/fixtures/harness-state/claude-compactrows-files-120.txt"),
                "⎿  Skills restored (caveman)",
            ),
            (
                include_str!("../../tests/fixtures/harness-state/claude-compactrows-long-80.txt"),
                "⎿  Skills restored (viz, scope, diagnose, tdd, caveman)",
            ),
            (
                include_str!("../../tests/fixtures/harness-state/claude-compactrows-skills-80.txt"),
                "⎿  Skills restored (caveman)",
            ),
            (PLAIN, ROW),
            (
                include_str!("../../tests/fixtures/harness-state/claude-compactrows-small-120.txt"),
                ROW,
            ),
        ] {
            compactrows_idle(screen, nearest);
        }
        let plain_spaces = FEW.replace('\u{a0}', " ");
        compactrows_idle(&plain_spaces, "⎿  Referenced file short1.md");
    }

    #[test]
    fn compactrows_skills_can_wrap_until_the_close() {
        let screen =
            include_str!("../../tests/fixtures/harness-state/claude-compactrows-manyskills-80.txt");
        compactrows_idle(
            screen,
            "arch-docs, adr, viz, scope, diagnose, tdd, caveman)",
        );
    }

    fn compactrows_unknown(block: &str) {
        let screen = swap_once(PLAIN, FIRST, block);
        let reading = read_frame(&screen, ToolKind::Claude).expect("still an empty composer");
        assert_eq!(reading.state, HarnessState::Unknown, "{block}");
        assert_eq!(
            classify(&screen, ToolKind::Claude),
            HarnessState::Unknown,
            "{block}"
        );
    }

    #[test]
    fn compactrows_requires_the_whole_block_in_order_with_nothing_between() {
        for block in [
            FILE_ROW.to_owned(),
            format!(" {FIRST}\n{FILE_ROW}"),
            format!("{FIRST} extra\n{FILE_ROW}"),
            format!("{}\n{FILE_ROW}", FIRST.replace("summary", "transcript")),
            format!("{FIRST}\n\n{FILE_ROW}"),
            format!("{FIRST}\n{FILE_ROW}\n\n{SKILL_ROW}"),
            format!("{FIRST}\n{SKILL_ROW}\n{FILE_ROW}"),
            format!("{FIRST}\n{SKILL_ROW}\n{SKILL_ROW}"),
            format!("{FIRST}\n     leftover"),
            format!("{FIRST}\n{SKILL_ROW}\n     leftover"),
            format!("{FIRST}\n{FILE_ROW}\n    four"),
            format!("{FIRST}\n{FILE_ROW}\n      six"),
            format!("{FIRST}\n{FILE_ROW}\n     ⎿  Unknown"),
            format!("{FIRST}\n{FILE_ROW}\n     ✻ Worked for 1s · done 9:00 AM\n{FILE_ROW}"),
            format!("{FIRST}\n{FILE_ROW}\n     ✶ Reading… (2s)\n{FILE_ROW}"),
            format!("{FIRST}\n{FILE_ROW}\n     \t✶ Reading… (2s)\n{FILE_ROW}"),
            format!("{FIRST}\n  ⎿  Referenced file"),
            format!("{FIRST}\n  ⎿  Skills restored ()"),
            format!("{FIRST}\n  ⎿  Skills restored ( )"),
            format!("{FIRST}\n  ⎿  Skills restored (\u{a0})"),
            format!("{FIRST}\n  ⎿  Skills restored (open"),
            format!("{FIRST}\n  ⎿  Skills restored ((extra))"),
            format!("{FIRST}\n  ⎿  Skills restored (one) extra"),
            format!("{FIRST}\n  ⎿  Skills restored (one,\n     two)\n     three"),
            format!(" {FIRST}\n {FILE_ROW}"),
            format!("{FIRST}\n {FILE_ROW}"),
            format!("{FIRST}\n{}", FILE_ROW.trim_start()),
        ] {
            compactrows_unknown(&block);
        }
        for row in ["another turn", "  ⎿  Recalled file x", "✶ Reading… (2s)"] {
            compactrows_unknown(&format!("{FIRST}\n{row}\n{FILE_ROW}"));
            compactrows_unknown(&format!("{FIRST}\n{FILE_ROW}\n{row}\n{SKILL_ROW}"));
        }
        compactrows_unknown(&format!("{FIRST}\n{FILE_ROW}\nanother turn"));
    }

    #[test]
    fn compactrows_a_more_recent_turn_or_an_occupied_box_still_wins() {
        // Five spaces here would make this a continuation of the file name.
        let foreign = swap_once(FEW, "file short1.md", "file short1.md\nnot familiar");
        let row = read_frame(&foreign, ToolKind::Claude).expect("an input frame");
        assert_eq!(row.current.as_deref(), Some("not familiar"));
        assert_eq!(row.state, HarnessState::Unknown);
        for (last, state) in [
            ("✶ Reading… (2s)", HarnessState::Busy),
            ("✶ Thinking… (2s)", HarnessState::Busy),
            ("✻ Worked for 1s · done 9:00 AM", HarnessState::Idle),
        ] {
            for indent in ["", "     "] {
                let frame = swap_once(
                    FEW,
                    "file short1.md",
                    &format!("file short1.md\n{indent}{last}"),
                );
                let reading = read_frame(&frame, ToolKind::Claude).expect("an input frame");
                assert_eq!(reading.current.as_deref(), Some(last));
                assert_eq!(reading.state, state);
            }
        }
        for screen in [
            swap_once(FEW, "❯\u{a0}", "❯ draft"),
            swap_once(FEW, "❯\u{a0}", "❯\u{a0}\n  1. Continue\n  2. Cancel"),
            swap_once(FEW, "accept edits on", "esc to interrupt"),
        ] {
            assert_eq!(
                classify(&screen, ToolKind::Claude),
                HarnessState::Unknown,
                "{screen}"
            );
        }
        // Replace the last blank, directly above the upper border.
        let (above, below) = FEW.rsplit_once("\n\n─").expect("blank over the box");
        let voice = format!("{above}\n     ⏺ REC · tap to send\n─{below}");
        assert_eq!(classify(&voice, ToolKind::Claude), HarnessState::Busy);
    }

    #[test]
    fn a_compacted_frame_with_a_passing_footer_is_idle() {
        let capture = bypass(COMPACTED);
        assert!(gate(&capture), "premise: a valid input frame");
        assert_eq!(classify(&capture, ToolKind::Claude), HarnessState::Idle);
    }

    #[test]
    fn only_an_exact_nearest_compacted_row_is_idle() {
        let capture = bypass(COMPACTED);
        for (nearest, want) in [
            (format!("{ROW}\n✶ Thinking… (2s)"), HarnessState::Busy),
            (format!("{ROW}\nan unfamiliar row"), HarnessState::Unknown),
            (ROW.replace("full", "the"), HarnessState::Unknown),
            (format!("Note: {ROW}"), HarnessState::Unknown),
            (format!("{ROW} again"), HarnessState::Unknown),
        ] {
            let frame = swap_once(&capture, ROW, &nearest);
            assert!(gate(&frame), "premise: {nearest}");
            assert_eq!(classify(&frame, ToolKind::Claude), want, "{nearest}");
        }
    }

    #[test]
    fn a_frame_reading_names_the_row_its_verdict_was_judged_by() {
        let unfamiliar = swap_once(&bypass(COMPACTED), ROW, "an unfamiliar row");
        let compacted = bypass(COMPACTED);
        for (capture, tool, state, row) in [
            (
                compacted.as_str(),
                ToolKind::Claude,
                HarnessState::Idle,
                ROW,
            ),
            (
                include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt"),
                ToolKind::Claude,
                HarnessState::Idle,
                "✻ Crunched for 16s · done 4:01 PM",
            ),
            (
                include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt"),
                ToolKind::Claude,
                HarnessState::Busy,
                "✻ Enchanting… (1m 2s · ↓ 2.9k tokens · still thinking with xhigh effort)",
            ),
            (
                include_str!("../../tests/fixtures/harness-state/codex-busy-280x40.txt"),
                ToolKind::Codex,
                HarnessState::Busy,
                "• Working (5m 03s • esc to interrupt)",
            ),
            (
                unfamiliar.as_str(),
                ToolKind::Claude,
                HarnessState::Unknown,
                "an unfamiliar row",
            ),
        ] {
            let frame = read_frame(capture, tool).expect("a recognized frame");
            assert_eq!((frame.state, frame.current.as_deref()), (state, Some(row)));
            assert_eq!(classify(capture, tool), state, "one parse, one verdict");
        }
    }

    #[test]
    fn a_frame_no_grammar_recognizes_reads_as_none() {
        let muse = include_str!("../../tests/fixtures/runtime-identity/muse-idle-plain-80x24.txt");
        for (capture, tool) in [
            (muse, ToolKind::Muse),
            (muse, ToolKind::OpenCode),
            ("", ToolKind::Claude),
            ("", ToolKind::Codex),
        ] {
            assert_eq!(read_frame(capture, tool), None, "{tool:?}");
        }
    }

    #[test]
    fn only_a_tool_drawing_the_grammar_it_is_routed_to_is_observable() {
        for tool in TOOLS {
            let drawn = matches!(tool, ToolKind::Claude | ToolKind::Codex);
            assert_eq!(observable(tool), drawn, "{tool:?}");
        }
    }

    #[test]
    fn a_compacting_frame_is_not_idle() {
        let capture = bypass(include_str!(
            "../../tests/fixtures/harness-state/claude-compacting-2.1.280.txt"
        ));
        assert!(gate(&capture), "premise: a valid input frame");
        assert_eq!(classify(&capture, ToolKind::Claude), HarnessState::Unknown);
    }

    #[test]
    fn a_dispatch_left_in_or_queued_above_the_box_is_not_idle() {
        for landed in [
            include_str!("../../tests/fixtures/claude-composer/claude-compact-staged-2.1.280.txt"),
            include_str!("../../tests/fixtures/claude-composer/claude-compact-queued-2.1.280.txt"),
        ] {
            let frame = bypass(landed);
            let row = frame
                .lines()
                .rfind(|line| line.starts_with('❯'))
                .expect("a box row");
            assert!(gate(&swap_once(&frame, row, "❯")), "premise: {row}");
            assert_eq!(classify(&frame, ToolKind::Claude), HarnessState::Unknown);
            assert!(has_human_draft(&frame, ToolKind::Claude), "{row}");
        }
    }

    #[test]
    fn a_compacted_frame_in_manual_mode_is_idle() {
        let lines = clean_lines(COMPACTED);
        let prompt = lines.iter().rposition(|line| *line == "❯");
        let nearest = &lines[prompt.expect("a bare prompt") - 2];
        assert!(super::claude_compacted(nearest), "premise: {nearest}");
        assert!(gate(COMPACTED), "the manual mode row closes the frame");
        assert_eq!(classify(COMPACTED, ToolKind::Claude), HarnessState::Idle);
    }

    #[test]
    fn the_compacted_row_changes_neither_identity_nor_draft() {
        let compacted = bypass(COMPACTED);
        let done = swap_once(&compacted, ROW, "✻ Worked for 2s · done 9:10 PM");
        let identity = current_identity(&compacted, ToolKind::Claude);
        assert_eq!(identity.effort.as_deref(), Some("xhigh"), "premise: read");
        assert_eq!(identity, current_identity(&done, ToolKind::Claude));
        let draft = has_human_draft(&compacted, ToolKind::Claude);
        assert!(!draft, "premise: an empty box");
        assert_eq!(draft, has_human_draft(&done, ToolKind::Claude));
    }

    #[test]
    fn a_real_opus_5_5_frame_reads_its_model_and_effort() {
        assert_eq!(
            current_identity(&bypass(COMPACTED), ToolKind::Claude),
            HarnessIdentity {
                model: Some("Opus 5.5".to_owned()),
                effort: Some("xhigh".to_owned())
            }
        );
    }

    #[test]
    fn claude_56_reads_the_live_opus_footer() {
        let frame = include_str!(
            "../../tests/fixtures/harness-state/unknownframe/C-idle-live-fullscreen-2.1.354-80x23.txt"
        );
        let identity = current_identity(frame, ToolKind::Claude);
        assert_eq!(identity.model.as_deref(), Some("Opus 5.6"));
        assert_eq!(identity.effort.as_deref(), Some("xhigh"));
    }

    #[test]
    fn a_measured_opus_5_5_1m_frame_reads_its_model_and_effort() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/harness-state/claude-opus55-1m-2.1.280.txt"),
                ToolKind::Claude
            ),
            HarnessIdentity {
                model: Some("Opus 5.5 (1M context)".to_owned()),
                effort: Some("max".to_owned())
            }
        );
    }

    #[test]
    fn a_fresh_claude_empty_box_is_idle_but_a_prompt_alone_is_not() {
        let border = "────────────────────────────────────────────────────────────────";
        let fresh = format!(
            "{border}\n❯\n{border}\n  🧠 Opus 5 (xhigh)  📁 ae\n  ⏵⏵ bypass permissions on\n"
        );
        assert_eq!(classify(&fresh, ToolKind::Claude), HarnessState::Idle);

        let ambiguous = format!(
            "unfamiliar current status\n{border}\n❯\n{border}\n  🧠 Opus 5 (xhigh)  📁 ae\n"
        );
        assert_eq!(
            classify(&ambiguous, ToolKind::Claude),
            HarnessState::Unknown,
            "prompt-visible without a known current status is not enough"
        );
    }

    #[test]
    fn witness_a_clipped_prompt_only_frames_are_unknown() {
        let live = include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        assert_eq!(classify(live, ToolKind::Claude), HarnessState::Idle);

        assert_eq!(
            classify("❯\n", ToolKind::Claude),
            HarnessState::Unknown,
            "a bare prompt has no positive current-frame evidence"
        );

        let border = "────────────────────────────────────────────────────────────────";
        let clipped = format!("{border}\n❯\n{border}\n");
        assert_eq!(
            classify(&clipped, ToolKind::Claude),
            HarnessState::Unknown,
            "a clipped input box has no positive current-frame evidence"
        );
    }

    #[test]
    fn an_old_quoted_busy_line_does_not_override_the_current_codex_idle_frame() {
        let capture =
            include_str!("../../tests/fixtures/harness-state/codex-idle-old-busy-280x40.txt");
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Idle);
    }

    #[test]
    fn a_short_live_codex_idle_frame_is_idle() {
        let capture = include_str!("../../tests/fixtures/harness-state/codex-idle-112x20.txt");
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Idle);
    }

    #[test]
    fn a_narrow_wrapped_live_codex_idle_frame_is_idle() {
        let capture =
            include_str!("../../tests/fixtures/harness-state/codex-idle-wrapped-112x40.txt");
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Idle);
    }

    #[test]
    fn current_identity_reads_real_claude_and_codex_footer_anchors() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/harness-state/claude-busy-280x40.txt"),
                ToolKind::Claude
            ),
            HarnessIdentity {
                model: Some("Opus 5".to_owned()),
                effort: Some("xhigh".to_owned())
            }
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity {
                model: Some("gpt-6-astra".to_owned()),
                effort: Some("xhigh".to_owned())
            }
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/claude-opus-1m.txt"),
                ToolKind::Claude
            ),
            HarnessIdentity {
                model: Some("Opus 5 (1M context)".to_owned()),
                effort: Some("xhigh".to_owned())
            }
        );
    }

    const WORKING_HINT: &str =
        include_str!("../../tests/fixtures/harness-state/codex-working-hint-0.159.2-215w.txt");
    const IDLE_HINT: &str =
        include_str!("../../tests/fixtures/harness-state/codex-idle-hint-0.159.2.txt");

    const WRAPPED_IDLE_WIDE: &str =
        include_str!("../../tests/fixtures/harness-state/codex-idle-hint-wrap-0.172-80w.txt");
    const WRAPPED_IDLE_NARROW: &str =
        include_str!("../../tests/fixtures/harness-state/codex-idle-hint-wrap-0.172-44w.txt");
    const WRAPPED_WORKING: &str = include_str!(
        "../../tests/fixtures/harness-state/codex-working-tip-hint-wrap-0.172-80w.txt"
    );
    const WRAPPED_WAITING: &str = include_str!(
        "../../tests/fixtures/harness-state/codex-waiting-terminal-hint-wrap-0.172-80w.txt"
    );

    fn assert_codex62_identity_only(capture: &str) {
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Unknown);
        assert!(!has_human_draft(capture, ToolKind::Codex));
        for identity in [
            current_identity(capture, ToolKind::Codex),
            observed_identity(capture, ToolKind::Codex),
        ] {
            assert_eq!(identity.model.as_deref(), Some("gpt-6.2-sol"));
            assert_eq!(identity.effort.as_deref(), Some("high"));
        }
    }

    #[test]
    fn codex62_footer_reads_the_wide_idle_capture_without_proving_idle() {
        assert_codex62_identity_only(WRAPPED_IDLE_WIDE);
    }

    #[test]
    fn codex62_footer_reads_the_three_row_idle_capture_without_proving_idle() {
        assert_codex62_identity_only(WRAPPED_IDLE_NARROW);
    }

    #[test]
    fn codex62_footer_reads_the_working_capture_without_changing_its_state() {
        assert_codex62_identity_only(WRAPPED_WORKING);
    }

    #[test]
    fn codex62_footer_reads_the_terminal_wait_capture_without_proving_idle() {
        assert_codex62_identity_only(WRAPPED_WAITING);
    }

    #[test]
    fn codex62_footer_accepts_the_two_exact_catalog_ids_on_the_old_cut() {
        for (token, id) in [
            ("GPT-6.2-Sol", "gpt-6.2-sol"),
            ("GpT-6.2-aStRa", "gpt-6.2-astra"),
        ] {
            let capture = format!("› Ask Codex to do anything\n\n  {token} xhigh · ~/work\n");
            let identity = observed_identity(&capture, ToolKind::Codex);
            assert_eq!(identity.model.as_deref(), Some(id));
            assert_eq!(identity.effort.as_deref(), Some("xhigh"));
            assert_eq!(classify(&capture, ToolKind::Codex), HarnessState::Idle);
        }
        let astra = WRAPPED_IDLE_NARROW.replace("GPT-6.2-Sol", "GPT-6.2-Astra");
        let identity = observed_identity(&astra, ToolKind::Codex);
        assert_eq!(identity.model.as_deref(), Some("gpt-6.2-astra"));
        assert_eq!(identity.effort.as_deref(), Some("high"));
        assert_eq!(classify(&astra, ToolKind::Codex), HarnessState::Unknown);
    }

    #[test]
    fn codex62_footer_keeps_the_model_allowlist_exact() {
        for token in ["gpt-6.2-solar", "gpt-6.2-astral", "gpt-6.2", "gpt-6.20-sol"] {
            let legacy = format!("› Ask Codex to do anything\n\n  {token} high · ~/work\n");
            let identity = observed_identity(&legacy, ToolKind::Codex);
            assert_eq!(identity.model, None, "{token}");
            assert_eq!(identity.effort.as_deref(), Some("high"), "{token}");

            let wrapped = WRAPPED_IDLE_WIDE.replace("GPT-6.2-Sol", token);
            assert_eq!(
                observed_identity(&wrapped, ToolKind::Codex),
                HarnessIdentity::default(),
                "{token}"
            );
        }
    }

    #[test]
    fn codex62_footer_accepts_the_complete_one_row_form_with_the_new_hint() {
        for hint in ["  ← for agents", "  ← for agents · ? for shortcuts"] {
            let capture =
                format!("› Ask Codex to do anything\n\n  GPT-6.2-Sol high · ~/work\n{hint}\n \n\n");
            assert_codex62_identity_only(&capture);
        }
    }

    #[test]
    fn codex62_footer_rejects_ambiguous_or_clipped_suffixes() {
        let wrap = WRAPPED_IDLE_WIDE;
        let old_hint = "  ? for shortcuts";
        let quoted_hint = "  ← for agents · ? for shortcuts";
        let without_last_hint = wrap
            .lines()
            .take(wrap.lines().count() - 1)
            .collect::<Vec<_>>()
            .join("\n");
        for (why, capture) in [
            (
                "four footer rows",
                WRAPPED_IDLE_NARROW.replace("  · weekly 0% left", "  · weekly\n  0% left"),
            ),
            (
                "second placeholder",
                format!("› Ask Codex to do anything\n\n{wrap}"),
            ),
            (
                "another footer in the transcript",
                format!("  GPT-6-Sol high · ~/other\n\n{wrap}"),
            ),
            (
                "another footer where a continuation belongs",
                wrap.replace("  0% left", "  GPT-6-Sol high · ~/other"),
            ),
            (
                "0.159 hint above a wrapped suffix",
                wrap.replace("  ← for agents · ? for shortcuts", old_hint),
            ),
            (
                "hint only in transcript",
                format!("{quoted_hint}\n{without_last_hint}\n"),
            ),
            (
                "hint followed by arbitrary text",
                wrap.replace("← for agents · ? for shortcuts", "← for agents unrelated"),
            ),
            (
                "draft over a quoted placeholder",
                wrap.replace(
                    "[redacted live transcript]\n\n› Ask Codex to do anything",
                    "› Ask Codex to do anything\n\n› draft in the live composer",
                ),
            ),
            (
                "modal across blank rows",
                wrap.replace(
                    "[redacted live transcript]",
                    "Allow command? Press enter to confirm or esc to cancel\n",
                ),
            ),
            (
                "break inside model",
                wrap.replace("GPT-6.2-Sol", "GPT-6.2-\n  Sol"),
            ),
            (
                "break inside effort",
                wrap.replace("Sol high", "Sol hi\n  gh"),
            ),
            (
                "continuation has no indent",
                wrap.replace("  0% left", "0% left"),
            ),
            (
                "continuation is transcript furniture",
                wrap.replace("  0% left", "  └ Tip: example"),
            ),
        ] {
            for identity in [
                current_identity(&capture, ToolKind::Codex),
                observed_identity(&capture, ToolKind::Codex),
            ] {
                assert_eq!(identity, HarnessIdentity::default(), "{why}: {capture}");
            }
        }
    }

    #[test]
    fn codex62_footer_does_not_reinterpret_a_hint_quoted_above_an_old_frame() {
        let original = "› Ask Codex to do anything\n\n  GPT-6-Astra high · ~/work\n";
        let quoted = format!("  ← for agents · ? for shortcuts\n\n{original}");
        assert_eq!(classify(&quoted, ToolKind::Codex), HarnessState::Idle);
        assert!(!has_human_draft(&quoted, ToolKind::Codex));
        let identity = observed_identity(&quoted, ToolKind::Codex);
        assert_eq!(identity.model.as_deref(), Some("gpt-6-astra"));
        assert_eq!(identity.effort.as_deref(), Some("high"));
    }

    #[test]
    fn codex62_footer_keeps_prior_frame_decisions_and_identities() {
        macro_rules! old {
            ($name:literal) => {
                include_str!(concat!("../../tests/fixtures/harness-state/", $name))
            };
        }
        use HarnessState::{Busy, CodexServiceWait, Idle, Unknown};

        for (capture, state, model, effort) in [
            (old!("codex-busy-280x40.txt"), Busy, "gpt-5.6-sol", "xhigh"),
            (
                old!("codex-idle-0.155.1-200x40.txt"),
                Idle,
                "gpt-6-astra",
                "low",
            ),
            (
                old!("codex-idle-0.156.1-200x40.txt"),
                Idle,
                "gpt-6-astra",
                "low",
            ),
            (old!("codex-idle-112x20.txt"), Idle, "gpt-6-astra", "xhigh"),
            (old!("codex-idle-112x40.txt"), Idle, "gpt-6-astra", "xhigh"),
            (
                old!("codex-idle-hint-0.159.2.txt"),
                Idle,
                "gpt-6.1-sol",
                "xhigh",
            ),
            (
                old!("codex-idle-old-busy-280x40.txt"),
                Idle,
                "gpt-5.6-sol",
                "xhigh",
            ),
            (
                old!("codex-idle-quoting-service-wait-0.156.1-200w.txt"),
                Idle,
                "gpt-6-astra",
                "low",
            ),
            (
                old!("codex-idle-wrapped-112x40.txt"),
                Idle,
                "gpt-6-astra",
                "xhigh",
            ),
            (
                old!("codex-starfield-216x6.txt"),
                Idle,
                "gpt-6-astra",
                "xhigh",
            ),
            (
                old!("codex-working-hint-0.159.2-215w.txt"),
                Busy,
                "gpt-6.1-sol",
                "high",
            ),
        ] {
            assert_eq!(classify(capture, ToolKind::Codex), state, "{capture}");
            assert!(!has_human_draft(capture, ToolKind::Codex), "{capture}");
            let identity = observed_identity(capture, ToolKind::Codex);
            assert_eq!(identity.model.as_deref(), Some(model), "{capture}");
            assert_eq!(identity.effort.as_deref(), Some(effort), "{capture}");
        }
        for (capture, state) in [
            (old!("codex-modal-112x40.txt"), Unknown),
            (old!("codex-service-wait-0.152.1-80w.txt"), CodexServiceWait),
            (
                old!("codex-service-wait-0.170.0-200w.txt"),
                CodexServiceWait,
            ),
            (old!("codex-service-wait-0.170.0-80w.txt"), CodexServiceWait),
            (
                old!("codex-service-wait-noretry-0.170.0-80w.txt"),
                CodexServiceWait,
            ),
        ] {
            assert_eq!(classify(capture, ToolKind::Codex), state, "{capture}");
            assert!(!has_human_draft(capture, ToolKind::Codex), "{capture}");
            assert_eq!(
                observed_identity(capture, ToolKind::Codex),
                HarnessIdentity::default(),
                "{capture}"
            );
        }
    }

    #[test]
    fn the_codex_agents_hint_takes_only_a_separated_warning_cell() {
        for (row, hint) in [
            ("  ← for agents", true),
            ("  ← for agents · ? for shortcuts", true),
            ("  ← for agents   ⚠ 2 warnings", true),
            ("  ← for agents · ? for shortcuts ⚠ 2 warnings", true),
            ("  ← for agents⚠ 2 warnings", false),
            ("  ← for agents · ? for shortcuts⚠ 2 warnings", false),
            ("  ← for agents   ⚠", false),
            ("← for agents", false),
        ] {
            assert_eq!(super::codex_agents_hint(row), hint, "{row:?}");
        }
    }

    fn without_hint(capture: &str) -> String {
        let rows: Vec<&str> = capture
            .lines()
            .filter(|row| !row.trim_start().starts_with(CODEX_HINT_ROW))
            .collect();
        rows.join("\n") + "\n"
    }

    /// The profile a lead launches on today is `-m gpt-6.1-sol`, so the model a
    /// human switches TO in that pane is one the closed list must already know:
    /// a footer id outside it proves no model, the drift row is never written
    /// and the manual choice is never followed. The frames are live codex
    /// 0.159 captures drawing the catalog name `GPT-6.1-Sol`, and each reads
    /// the same with and without the `? for shortcuts` row under its footer —
    /// the working one, whose `└ Tip:` row sits between the Working line and
    /// the composer, as BUSY.
    #[test]
    fn a_measured_gpt_6_1_sol_frame_reads_as_the_id_the_profile_launches() {
        for (capture, state, effort) in [
            (WORKING_HINT, HarnessState::Busy, "high"),
            (IDLE_HINT, HarnessState::Idle, "xhigh"),
        ] {
            let bare = without_hint(capture);
            assert!(!bare.contains(CODEX_HINT_ROW));
            for frame in [capture, bare.as_str()] {
                assert_eq!(classify(frame, ToolKind::Codex), state);
                assert_eq!(
                    current_identity(frame, ToolKind::Codex),
                    HarnessIdentity {
                        model: Some("gpt-6.1-sol".to_owned()),
                        effort: Some(effort.to_owned())
                    }
                );
            }
            assert!(!has_human_draft(capture, ToolKind::Codex));
        }
    }

    /// Only a LAST hint row and a Tip row directly under the Working line are
    /// set aside: a quoted hint, a hint between composer and footer, an OLD
    /// Working row further up, and a Tip with no Working row above are read as
    /// they always were.
    #[test]
    fn a_quoted_hint_or_tip_row_moves_nothing() {
        let idle = without_hint(IDLE_HINT);
        let quoted = format!("  ? for shortcuts quoted\n{idle}");
        assert_eq!(classify(&quoted, ToolKind::Codex), HarnessState::Idle);
        let between = idle.replace("\n\n  GPT-6.1-Sol", "\n  ? for shortcuts\n  GPT-6.1-Sol");
        assert_ne!(between, idle);
        assert_eq!(classify(&between, ToolKind::Codex), HarnessState::Unknown);
        let old = format!("• Working (9s • esc to interrupt)\n  └ Tip: old\nanswer\n{idle}");
        assert_eq!(classify(&old, ToolKind::Codex), HarnessState::Idle);
        let tip = format!("answer\n  └ Tip: quoted\n{idle}");
        assert_eq!(classify(&tip, ToolKind::Codex), HarnessState::Idle);
    }

    /// The Working line proves a turn only WHOLE — its head and its tail: a row
    /// that starts like it or ends like it is not one.
    #[test]
    fn a_half_drawn_working_row_proves_no_turn() {
        for edited in [
            WORKING_HINT.replace("esc to interrupt)", "esc to stop)"),
            WORKING_HINT.replace("• Working (", "• Working on ("),
        ] {
            assert_ne!(edited, WORKING_HINT);
            assert_eq!(classify(&edited, ToolKind::Codex), HarnessState::Idle);
        }
    }

    /// No frame measured before codex 0.159 draws either row, so setting them
    /// aside changes none of the earlier fixtures.
    #[test]
    fn no_earlier_codex_fixture_draws_the_hint_or_tip_row() {
        for capture in [
            include_str!("../../tests/fixtures/harness-state/codex-busy-280x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-112x20.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-wrapped-112x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-old-busy-280x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-modal-112x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-starfield-216x6.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-0.155.1-200x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-0.156.1-200x40.txt"),
        ] {
            assert!(!capture.contains(CODEX_HINT_ROW) && !capture.contains(CODEX_TIP_ROW));
        }
    }

    #[test]
    fn current_identity_keeps_unknown_fields_independent() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/codex-unknown-model.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity {
                model: None,
                effort: Some("high".to_owned())
            }
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/claude-unknown-model.txt"),
                ToolKind::Claude
            ),
            HarnessIdentity {
                model: None,
                effort: Some("medium".to_owned())
            }
        );
        assert_eq!(
            current_identity(
                include_str!(
                    "../../tests/fixtures/runtime-identity/codex-known-model-unknown-effort.txt"
                ),
                ToolKind::Codex
            ),
            HarnessIdentity {
                model: Some("gpt-5.6-sol".to_owned()),
                effort: None
            }
        );
        assert_eq!(
            current_identity(
                include_str!(
                    "../../tests/fixtures/runtime-identity/claude-known-model-unknown-effort.txt"
                ),
                ToolKind::Claude
            ),
            // `(bespoke)` is no effort, so this is a variant nobody measured:
            // no model, never its base.
            HarnessIdentity {
                model: None,
                effort: None
            }
        );
    }

    #[test]
    fn current_identity_rejects_modal_and_clipped_frames() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/harness-state/codex-modal-112x40.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity("❯\n", ToolKind::Claude),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/codex-hostile-footer.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/codex-control-token.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity {
                model: None,
                effort: Some("high".to_owned())
            }
        );
        let two_lines_above =
            include_str!("../../tests/fixtures/runtime-identity/codex-modal-two-lines-above.txt");
        assert_eq!(
            classify(two_lines_above, ToolKind::Codex),
            HarnessState::Idle
        );
        assert_eq!(
            current_identity(two_lines_above, ToolKind::Codex),
            HarnessIdentity {
                model: Some("gpt-6-astra".to_owned()),
                effort: Some("xhigh".to_owned())
            }
        );
    }

    #[test]
    fn current_identity_bounded_model_table_covers_configured_fleet() {
        for (model, expected) in [
            ("gpt-5.6-luna", "gpt-5.6-luna"),
            ("gpt-5.6-sol", "gpt-5.6-sol"),
            ("gpt-5.6-terra", "gpt-5.6-terra"),
            ("gpt-6-astra", "gpt-6-astra"),
        ] {
            let capture = format!("› Ask Codex to do anything\n\n  {model} high · ~/ae\n");
            assert_eq!(
                current_identity(&capture, ToolKind::Codex).model.as_deref(),
                Some(expected)
            );
        }
        for model in ["Fable 5.1", "Opus 4.8", "Opus 5"] {
            let capture =
                format!("────\n❯\n────\n  🧠 {model} (high)  📁 ae\n  ⏵⏵ bypass permissions on\n");
            assert_eq!(
                current_identity(&capture, ToolKind::Claude)
                    .model
                    .as_deref(),
                Some(model)
            );
        }
        for model in ["Opus 50", "Opus 5 (unrecognised context)"] {
            let capture =
                format!("────\n❯\n────\n  🧠 {model} (high)  📁 ae\n  ⏵⏵ bypass permissions on\n");
            assert_eq!(
                current_identity(&capture, ToolKind::Claude),
                HarnessIdentity {
                    model: None,
                    effort: Some("high".to_owned())
                }
            );
        }
        let later_path = "────\n❯\n────\n  🧠 Opus 5  📁 ae (high)\n  ⏵⏵ bypass permissions on\n";
        assert_eq!(
            current_identity(later_path, ToolKind::Claude),
            HarnessIdentity {
                model: Some("Opus 5".to_owned()),
                effort: None
            }
        );
        let model_without_effort =
            "────\n❯\n────\n  🧠 Opus 5 (1M context)  📁 ae\n  ⏵⏵ bypass permissions on\n";
        assert_eq!(
            current_identity(model_without_effort, ToolKind::Claude),
            HarnessIdentity {
                model: Some("Opus 5 (1M context)".to_owned()),
                effort: None
            }
        );
    }

    #[test]
    fn a_suffix_that_is_no_effort_leaves_the_model_unknown() {
        for (drawn, model, effort) in [
            ("Fable 5.1 (1M context)", None, None),
            ("Opus 5.5", Some("Opus 5.5"), None),
            ("Sonnet 5.5", Some("Sonnet 5.5"), None),
            ("Sonnet 5.5 (xhigh)", Some("Sonnet 5.5"), Some("xhigh")),
            ("Sonnet 5.5 (1M context)", None, None),
            ("Opus 5.6 (1M context) (high)", None, Some("high")),
            ("Sonnet 5.6 (1M context) (high)", None, Some("high")),
            ("Sonnet 5.60 (high)", None, Some("high")),
            ("Opus 5.5 (1M context)", Some("Opus 5.5 (1M context)"), None),
            ("Opus 5.5 (2M context) (xhigh)", None, Some("xhigh")),
            ("Opus 5.5 (2M context)", None, None),
            ("Opus 5.5 (1m context) (max)", None, Some("max")),
            ("Opus 5.5 (1M context)(max)", None, None),
            ("Opus 5.50 (high)", None, Some("high")),
            ("opus 5.5 (high)", None, Some("high")),
        ] {
            let capture =
                format!("────\n❯\n────\n  🧠 {drawn}  📁 ae\n  ⏵⏵ bypass permissions on\n");
            let expected = HarnessIdentity {
                model: model.map(str::to_owned),
                effort: effort.map(str::to_owned),
            };
            assert_eq!(
                current_identity(&capture, ToolKind::Claude),
                expected,
                "{drawn}"
            );
        }
    }

    #[test]
    fn current_identity_tracks_changed_effort_and_ignores_historical_footer() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/codex-sol-medium.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity {
                model: Some("gpt-5.6-sol".to_owned()),
                effort: Some("medium".to_owned())
            }
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/codex-historical-conflict.txt"),
                ToolKind::Codex
            ),
            HarnessIdentity {
                model: Some("gpt-6-astra".to_owned()),
                effort: Some("low".to_owned())
            }
        );
    }

    #[test]
    fn current_identity_rejects_draft_and_unsupported_frames() {
        assert_eq!(
            current_identity(
                "[redacted]\n› keep this unsent\n\n  gpt-5.6-sol xhigh · ~/ae\n",
                ToolKind::Codex
            ),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt"),
                ToolKind::Grok
            ),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_muse_composer_footer_proves_model_and_effort() {
        let expected = HarnessIdentity {
            model: Some("muse-spark-1.3".to_owned()),
            effort: Some("max".to_owned()),
        };
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/muse-idle-plain-80x24.txt"),
                ToolKind::Muse
            ),
            expected
        );
        // A staged turn keeps the same footer, with a hint after the mode.
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/muse-occupied-plain-80x24.txt"),
                ToolKind::Muse
            ),
            expected
        );
    }

    #[test]
    fn a_muse_footer_without_its_composer_rule_is_unobserved() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/muse-transcript-only.txt"),
                ToolKind::Muse
            ),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_blank_muse_frame_is_unobserved() {
        assert_eq!(
            current_identity("", ToolKind::Muse),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity("\n \n", ToolKind::Muse),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn an_opencode_composer_status_row_proves_model_and_effort() {
        assert_eq!(
            current_identity(
                include_str!(
                    "../../tests/fixtures/runtime-identity/opencode-composed-plain-80x24.txt"
                ),
                ToolKind::OpenCode
            ),
            HarnessIdentity {
                model: Some("DeepSeek V4.1 Flash OpenRouter".to_owned()),
                effort: Some("max".to_owned()),
            }
        );
    }

    #[test]
    fn an_opencode_seat_with_history_observes_its_model_at_both_widths() {
        const HISTORY_EMPTY: &str =
            include_str!("../../tests/fixtures/opencode-composer/opencode-history-empty-80x24.txt");
        const HISTORY_EMPTY_WIDE: &str = include_str!(
            "../../tests/fixtures/opencode-composer/opencode-history-empty-200x50.txt"
        );
        const HISTORY_DRAFT: &str =
            include_str!("../../tests/fixtures/opencode-composer/opencode-history-draft-80x24.txt");
        let observed = HarnessIdentity {
            model: Some("DeepSeek V4.1 Flash OpenRouter".to_owned()),
            effort: Some("max".to_owned()),
        };
        assert_eq!(
            observed_identity(HISTORY_EMPTY, ToolKind::OpenCode),
            observed
        );
        assert_eq!(
            observed_identity(HISTORY_EMPTY_WIDE, ToolKind::OpenCode),
            observed,
            "the sidebar tail past the edge run never reaches the split"
        );
        assert_eq!(
            observed_identity(HISTORY_DRAFT, ToolKind::OpenCode),
            HarnessIdentity::default(),
            "a draft refuses the gate, so the status row is not read"
        );
    }

    #[test]
    fn an_unmeasured_status_shape_is_unobserved() {
        // The picker cell keeps the strict policy — exactly three fields
        // plus the closed effort vocabulary — while delivery proves
        // structure alone (pinned in region).
        let frame = |status: &str| format!("  ┃\n  ┃\n  ┃  {status}\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n");
        assert_eq!(
            observed_identity(&frame("Build · m · reasoning"), ToolKind::OpenCode),
            HarnessIdentity::default()
        );
        assert_eq!(
            observed_identity(&frame("Build · m"), ToolKind::OpenCode),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn an_opencode_status_row_without_the_composer_edge_is_unobserved() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/opencode-transcript-only.txt"),
                ToolKind::OpenCode
            ),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_blank_opencode_frame_is_unobserved() {
        assert_eq!(
            current_identity("", ToolKind::OpenCode),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity("\n\n", ToolKind::OpenCode),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_grok_composer_border_proves_model_and_effort() {
        let expected = HarnessIdentity {
            model: Some("Grok 4.6".to_owned()),
            effort: Some("high".to_owned()),
        };
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/grok-composer/grok-composed-frame-80x24.txt"),
                ToolKind::Grok
            ),
            expected
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/grok-composer/grok-composed-frame.txt"),
                ToolKind::Grok
            ),
            expected
        );
    }

    #[test]
    fn a_grok_border_echo_above_the_live_frame_is_unobserved() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/runtime-identity/grok-transcript-only.txt"),
                ToolKind::Grok
            ),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_blank_grok_frame_is_unobserved() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/grok-composer/grok-boot-frame.txt"),
                ToolKind::Grok
            ),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity("", ToolKind::Grok),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn an_agy_model_label_proves_model_and_effort() {
        let expected = HarnessIdentity {
            model: Some("Gemini 3.8 Flash".to_owned()),
            effort: Some("high".to_owned()),
        };
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/agy-composer/agy-composed-frame.txt"),
                ToolKind::Agy
            ),
            expected
        );
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/agy-composer/agy-draft-frame-80x24.txt"),
                ToolKind::Agy
            ),
            expected
        );
    }

    #[test]
    fn an_agy_trust_modal_is_not_the_live_composer() {
        // The modal carries the label with no rule anywhere; the composer's
        // rule proximity is the anchor, so the modal is unobserved.
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/agy-composer/agy-trust-modal-frame.txt"),
                ToolKind::Agy
            ),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn an_agy_label_echo_without_a_live_footer_is_unobserved() {
        let echoed = include_str!("../../tests/fixtures/runtime-identity/agy-transcript-only.txt");
        assert_eq!(
            current_identity(echoed, ToolKind::Agy),
            HarnessIdentity::default()
        );
        // The anchor is the rule above the LAST row, not the row order: with
        // the hint row deleted the label is not last and still unobserved.
        let without_hint = echoed
            .lines()
            .filter(|line| !line.contains("? for shortcuts"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            current_identity(&without_hint, ToolKind::Agy),
            HarnessIdentity::default()
        );
        // A lone label as the LAST row with no rule above it is not the live
        // composer: the rule proximity is the anchor that refuses it.
        assert_eq!(
            current_identity("Gemini 3.8 Flash · high\n", ToolKind::Agy),
            HarnessIdentity::default()
        );
        // A sentence that happens to end in ` · high` is not a label.
        let sentence = format!("{}\nbudget · plan · quota is · high\n", "─".repeat(40));
        assert_eq!(
            current_identity(&sentence, ToolKind::Agy),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_boot_agy_frame_is_unobserved() {
        assert_eq!(
            current_identity(
                include_str!("../../tests/fixtures/agy-composer/agy-boot-frame.txt"),
                ToolKind::Agy
            ),
            HarnessIdentity::default()
        );
    }

    #[test]
    fn a_modal_over_an_input_box_is_unknown() {
        let capture = include_str!("../../tests/fixtures/harness-state/codex-modal-112x40.txt");
        assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Unknown);
    }

    #[test]
    fn unsupported_harnesses_are_unknown_even_with_a_familiar_prompt() {
        let capture = include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt");
        assert_eq!(classify(capture, ToolKind::Grok), HarnessState::Unknown);
    }

    #[test]
    fn a_claude_failure_hint_row_is_no_draft_and_every_other_row_text_is() {
        let border = "────────────────────────────────────────────────────────────────";
        let boxed = |row: &str| {
            format!(
                "{border}\n❯ {row}\n{border}\n  🧠 Opus 5 (xhigh)  📁 ae\n  ⏵⏵ bypass permissions on\n"
            )
        };
        assert!(gate(&boxed("")), "premise: a valid input frame");
        for hint in [
            "Resend your message to try again",
            "Once fixed, resend your message",
            "Run /rewind to go back",
        ] {
            assert!(!has_human_draft(&boxed(hint), ToolKind::Claude), "{hint}");
            // The NBSP claude draws after the ornament reads the same.
            let nbsp = boxed(hint).replace("❯ ", "❯\u{a0}");
            assert!(!has_human_draft(&nbsp, ToolKind::Claude), "{hint} (nbsp)");
            // Anything beside the hint, or another casing, is a draft.
            for other in [
                format!("{hint} now"),
                format!("typed {hint}"),
                hint.to_lowercase(),
            ] {
                assert!(has_human_draft(&boxed(&other), ToolKind::Claude), "{other}");
            }
        }
        // The queue hint belongs to a running turn: it stays what it was.
        assert!(has_human_draft(
            &boxed("Press up to edit queued messages"),
            ToolKind::Claude
        ));
        // The hint belongs to claude's grammar alone.
        let codex =
            "[redacted]\n› Resend your message to try again\n\n  gpt-5.6-sol xhigh · ~/ae\n";
        assert!(has_human_draft(codex, ToolKind::Codex));
    }

    #[test]
    fn only_current_modeled_input_text_is_a_human_draft() {
        let draft = "[redacted]\n› keep this unsent\n\n  gpt-5.6-sol xhigh · ~/ae\n";
        assert!(has_human_draft(draft, ToolKind::Codex));
        let border = "────────────────────────────────────────────────────────────────";
        let claude = format!(
            "{border}\n❯ keep this unsent\n{border}\n  🧠 Opus 5 (xhigh)  📁 ae\n  ⏵⏵ bypass permissions on\n"
        );
        assert!(has_human_draft(&claude, ToolKind::Claude));
        assert!(!has_human_draft(
            include_str!("../../tests/fixtures/harness-state/codex-busy-280x40.txt"),
            ToolKind::Codex
        ));
        assert!(!has_human_draft("❯ draft", ToolKind::Grok));
    }

    /// Codex's idle starfield, as measured (provenance beside the fixture).
    const CODEX_STARFIELD: &str =
        include_str!("../../tests/fixtures/harness-state/codex-starfield-216x6.txt");

    #[test]
    fn a_codex_starfield_is_furniture_to_the_frame_grammar() {
        assert_eq!(
            classify(CODEX_STARFIELD, ToolKind::Codex),
            HarnessState::Idle
        );
        assert!(!has_human_draft(CODEX_STARFIELD, ToolKind::Codex));
        let busy = CODEX_STARFIELD.replace(
            "  Worked for 14m 51s · done 12:00 PM",
            "• Working (9s • esc to interrupt)  ⠁ ⠈",
        );
        assert_eq!(classify(&busy, ToolKind::Codex), HarnessState::Busy);
        // A dot where a footer space was, and dots trailing it.
        let footer = CODEX_STARFIELD.replace("gpt-6-astra xhigh ·", "gpt-6-astra⠁xhigh ·  ⠂");
        assert_eq!(classify(&footer, ToolKind::Codex), HarnessState::Idle);
        let frame = |composer: &str| {
            format!("• ok\n ⠈   ⠁\n{composer}\n   ⠐  ⠄\n  gpt-6-astra xhigh · ~/ae\n")
        };
        // The letter shimmer swaps placeholder cells for dots.
        let shimmer = frame("›⠁Ask Codex to do a⠈yth⢀ng  ⠂");
        assert_eq!(classify(&shimmer, ToolKind::Codex), HarnessState::Idle);
        assert!(!has_human_draft(&shimmer, ToolKind::Codex));
        let draft = frame("› fix the bug ⠁  ⠈");
        assert!(has_human_draft(&draft, ToolKind::Codex));
        assert_eq!(classify(&draft, ToolKind::Codex), HarnessState::Unknown);
        assert_eq!(
            current_identity(&draft, ToolKind::Codex),
            HarnessIdentity::default()
        );
        assert_eq!(
            current_identity(&shimmer, ToolKind::Codex).model.as_deref(),
            Some("gpt-6-astra")
        );
        // No draft is read over a footer that is not codex's.
        let foreign = draft.replace("gpt-6-astra xhigh", "claude-x xhigh");
        assert!(!has_human_draft(&foreign, ToolKind::Codex));
        // A dot never stands in for the ornament, and a letter never for a dot.
        let ornament = frame("⠁ Ask Codex to do anything");
        assert_eq!(classify(&ornament, ToolKind::Codex), HarnessState::Unknown);
        let respelled = frame("› Ask Codex to do anythinG");
        assert_eq!(classify(&respelled, ToolKind::Codex), HarnessState::Unknown);
        assert!(has_human_draft(&respelled, ToolKind::Codex));
        // Dots alone after the ornament are no draft, and no placeholder
        // either: the frame stays unrecognised rather than guessed idle.
        let dots = frame("›⠁  ⠈ ⠂");
        assert!(!has_human_draft(&dots, ToolKind::Codex));
        assert_eq!(classify(&dots, ToolKind::Codex), HarnessState::Unknown);
        // An empty box is no draft either (it read as one before the dots).
        assert!(!has_human_draft(&frame("›"), ToolKind::Codex));
        let short = frame("›⠁Ask Codex");
        assert_eq!(classify(&short, ToolKind::Codex), HarnessState::Unknown);
        assert!(has_human_draft(&short, ToolKind::Codex));
    }

    #[test]
    fn codex_0_156_capitalises_its_footer_model_and_still_classifies() {
        for capture in [
            include_str!("../../tests/fixtures/harness-state/codex-idle-0.155.1-200x40.txt"),
            include_str!("../../tests/fixtures/harness-state/codex-idle-0.156.1-200x40.txt"),
        ] {
            assert_eq!(classify(capture, ToolKind::Codex), HarnessState::Idle);
            let busy = capture.replace("  12:50", "• Working (3s • esc to interrupt)");
            let busy = busy.replace("  done 12:53 PM", "• Working (3s • esc to interrupt)");
            assert_eq!(classify(&busy, ToolKind::Codex), HarnessState::Busy);
        }
        let other = "› Ask Codex to do anything\n\n  claude-x high · ~/ae\n";
        assert_eq!(classify(other, ToolKind::Codex), HarnessState::Unknown);
        let effort = "› Ask Codex to do anything\n\n  GPT-6-Astra turbo · ~/ae\n";
        assert_eq!(classify(effort, ToolKind::Codex), HarnessState::Unknown);
    }

    #[test]
    fn a_codex_display_name_reads_as_the_id_its_flag_takes() {
        // Measured on 0.156.1: `-m <id>` draws the catalog name, and the API
        // refuses that name as a model (400 on the first turn).
        let footer = |drawn: &str| {
            format!(
                "› Ask Codex to do anything\n\n  {drawn} xhigh · ~/projects/workspace/ae · main\n"
            )
        };
        for (drawn, id) in [
            ("GPT-6-Sol", "gpt-6-sol"),
            ("GPT-6-Luna", "gpt-6-luna"),
            ("GPT-6-Astra", "gpt-6-astra"),
            ("GPT-5.6-Sol", "gpt-5.6-sol"),
            ("GPT-5.6-Luna", "gpt-5.6-luna"),
            ("GPT-5.6-Terra", "gpt-5.6-terra"),
            ("GPT-6-SOL", "gpt-6-sol"),
            ("gpt-6-luna", "gpt-6-luna"),
        ] {
            assert_eq!(
                current_identity(&footer(drawn), ToolKind::Codex),
                HarnessIdentity {
                    model: Some(id.to_owned()),
                    effort: Some("xhigh".to_owned())
                },
                "{drawn}"
            );
        }
        // An id codex does not know is drawn raw; near misses are no model.
        for drawn in ["gpt-6-nosuchmodel", "GPT-6-Astral", "GPT-6", "GPT‐6‐Sol"] {
            assert_eq!(
                current_identity(&footer(drawn), ToolKind::Codex).model,
                None,
                "{drawn}"
            );
        }
        for (capture, drawn) in [
            (
                include_str!("../../tests/fixtures/harness-state/codex-idle-0.155.1-200x40.txt"),
                "gpt-6-astra",
            ),
            (
                include_str!("../../tests/fixtures/harness-state/codex-idle-0.156.1-200x40.txt"),
                "GPT-6-Astra",
            ),
        ] {
            assert!(capture.contains(&format!("  {drawn} low · ")), "{drawn}");
            let identity = current_identity(capture, ToolKind::Codex);
            assert_eq!(identity.model.as_deref(), Some("gpt-6-astra"), "{drawn}");
            // The profile's lowercase pin is satisfied: no drift row is written.
            assert_eq!(
                crate::model_drift::decide(
                    &identity,
                    Some("gpt-6-astra"),
                    crate::tool::PinMatch::Exact
                ),
                crate::model_drift::Decision::Retire,
                "{drawn}"
            );
        }
    }

    #[test]
    fn a_six_pointed_star_is_claudes_spinner_too() {
        // Measured rows, Claude Code 2.1.280 (ctxprobe compact-002..004).
        for row in [
            "✶ Crystallizing… (2s · thinking with xhigh effort)",
            "✶ Crystallizing… (4s · thinking with xhigh effort)",
            "✶ Crystallizing… (6s · ↓ 113 tokens · thought for 4s)",
        ] {
            assert!(super::claude_spinner(row), "{row}");
            let frame = format!(
                "{row}\n\n────\n❯\n────\n  🧠 Opus 5.5 (xhigh)  📁 seat\n  ⏵⏵ bypass permissions on\n"
            );
            assert_eq!(classify(&frame, ToolKind::Claude), HarnessState::Busy);
        }
        assert!(!super::claude_spinner("✶ Crystallizing…"));
    }

    #[test]
    fn a_historical_prompt_above_a_modal_is_not_a_current_human_draft() {
        let codex = "› [redacted submitted turn]\nAllow command? Press enter to confirm\n\n  gpt-6-astra xhigh · ~/ae\n";
        assert!(!has_human_draft(codex, ToolKind::Codex));

        let claude = "❯ [redacted submitted turn]\nAllow command? Press enter to confirm\n";
        assert!(!has_human_draft(claude, ToolKind::Claude));
    }

    #[test]
    fn observed_option_is_total_and_idle_carry_round_trips() {
        let carry = IdleCarry {
            since_epoch: 42,
            nudges: 2,
            undelivered: 1,
            identity: 99,
            declaration: Some(7),
        };
        let encoded = encode_idle(carry);
        assert_eq!(decode_idle(&encoded), Some(carry));
        assert_eq!(observed_from_option(&encoded), HarnessState::Idle);
        assert_eq!(
            decode_idle("idle:42:2:1:99"),
            Some(IdleCarry {
                declaration: None,
                ..carry
            }),
            "the pre-declaration-marker carry stays readable"
        );
        assert_eq!(observed_from_option("busy"), HarnessState::Busy);
        for malformed in [
            "",
            "idle:x:2:1:99",
            "idle:42:2:1",
            "idle:42:2:1:99:x",
            "busy:junk",
            "modal",
        ] {
            assert_eq!(
                observed_from_option(malformed),
                HarnessState::Unknown,
                "{malformed}"
            );
            assert_eq!(decode_idle(malformed), None, "{malformed}");
        }
    }

    #[test]
    fn every_intended_valid_observed_fuzz_seed_decodes_without_normalization() {
        for (name, seed) in [
            (
                "current-idle",
                include_str!("../../fuzz/seeds/harness_observed/current-idle"),
            ),
            (
                "current-unknown",
                include_str!("../../fuzz/seeds/harness_observed/current-unknown"),
            ),
            (
                "legacy-idle",
                include_str!("../../fuzz/seeds/harness_observed/legacy-idle"),
            ),
        ] {
            assert!(decode_idle(seed).is_some(), "{name}: {seed:?}");
        }
    }

    /// The residual the module doc names, closed for the four bottom-anchored
    /// grammars: a frame that ENDS at the tool's live geometry while the
    /// tool's own composer is absent must not read as observed.
    ///
    /// Each hostile capture is DERIVED from the measured fixture beside it by
    /// removing only the composer, so the footer, the rule and the row order
    /// the grammar anchors on are the recorded bytes. The ungated read is
    /// asserted to still see a model on every one of them — without that, a
    /// mutant that deletes the gate would have nothing to fail.
    #[test]
    fn a_quoted_frame_without_the_tools_composer_is_not_observed() {
        const DRAFT: &str = " half a thought";
        let muse = include_str!("../../tests/fixtures/runtime-identity/muse-idle-plain-80x24.txt");
        // Drop the composer row and the rule that opens it; the closing rule
        // and the footer under it — the whole of what `RuleFooter` reads —
        // stay exactly where the capture put them.
        let quoted_muse: String = muse
            .lines()
            .filter(|line| !line.trim_start().starts_with('\u{276f}'))
            .collect::<Vec<_>>()
            .join("\n");
        let grok = include_str!("../../tests/fixtures/grok-composer/grok-composed-frame-80x24.txt");
        // Grok's border IS its identity row, so the composer cannot be taken
        // away without taking the model with it. A DRAFT is the honest second
        // case: the box and the label both survive one, and `composed_ui`
        // refuses it because a paste would merge with the human's text. The
        // refusal is that rule and not broken geometry — the ungated assert
        // below proves the bottom edge and its measured slack are still
        // exactly where `current_grok_identity` demands them, and the same
        // capture WITHOUT the draft is pinned observed in the test beneath
        // this one.
        let drafted_grok: String = grok
            .lines()
            .map(|line| match line.split_once('\u{276f}') {
                // The rail row's padding absorbs the draft, so the box keeps
                // the width the capture measured.
                Some((head, pad)) if pad.len() >= DRAFT.len() => {
                    format!("{head}\u{276f}{DRAFT}{}", &pad[DRAFT.len()..])
                }
                _ => line.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("\n");

        for (name, capture, tool) in [
            ("muse", quoted_muse.as_str(), ToolKind::Muse),
            ("grok", drafted_grok.as_str(), ToolKind::Grok),
            (
                "agy",
                include_str!("../../tests/fixtures/agy-composer/agy-draft-frame-80x24.txt"),
                ToolKind::Agy,
            ),
        ] {
            assert!(
                current_identity(capture, tool).model.is_some(),
                "{name}: the ungated grammar must still read a model here, or this \
                 fixture proves nothing about the gate"
            );
            assert_eq!(
                observed_identity(capture, tool),
                HarnessIdentity::default(),
                "{name}: a frame without the tool's own live composer is unobserved"
            );
        }
    }

    /// The gate must not cost a single live frame its identity. Every measured
    /// composer fixture reads the same through it as around it.
    #[test]
    fn every_modelled_tool_still_observes_through_the_composer_gate() {
        for (name, capture, tool) in [
            (
                "claude",
                include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt"),
                ToolKind::Claude,
            ),
            (
                "codex",
                include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt"),
                ToolKind::Codex,
            ),
            (
                "muse",
                include_str!("../../tests/fixtures/runtime-identity/muse-idle-plain-80x24.txt"),
                ToolKind::Muse,
            ),
            (
                "muse-occupied",
                include_str!("../../tests/fixtures/runtime-identity/muse-occupied-plain-80x24.txt"),
                ToolKind::Muse,
            ),
            (
                "opencode",
                include_str!(
                    "../../tests/fixtures/runtime-identity/opencode-composed-plain-80x24.txt"
                ),
                ToolKind::OpenCode,
            ),
            (
                "grok",
                include_str!("../../tests/fixtures/grok-composer/grok-composed-frame-80x24.txt"),
                ToolKind::Grok,
            ),
            (
                "agy",
                include_str!("../../tests/fixtures/agy-composer/agy-composed-frame.txt"),
                ToolKind::Agy,
            ),
        ] {
            assert_eq!(
                observed_identity(capture, tool),
                current_identity(capture, tool),
                "{name}: the gate changed a live frame's answer"
            );
        }
        // An unmodelled tool proves nothing either way, gated or not.
        assert_eq!(
            observed_identity(
                include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt"),
                ToolKind::Gemini
            ),
            HarnessIdentity::default()
        );
    }

    /// codex-cli 0.174.0 draws its composer between two full-width rules when it
    /// does not know the terminal's background. Measured frames, read as the
    /// plain text the watchdog captures; the state each one must prove is what
    /// codex was doing when it was captured.
    /// Provenance: tests/fixtures/codex-composer/README.md.
    mod ruled {
        use super::super::{
            HarnessIdentity, HarnessState, Release, classify, classify_seat, current_identity,
            has_human_draft, is_effort_word, observed_identity, parse_codex_identity, read_frame,
        };
        use crate::tool::ToolKind;

        macro_rules! frame {
            ($name:literal) => {
                include_str!(concat!(
                    "../../tests/fixtures/codex-composer/",
                    $name,
                    ".esc"
                ))
            };
        }

        const IDLE_80: &str = frame!("codex-idle-0.174.0-80x30");
        const IDLE_88: &str = frame!("codex-idle-0.174.0-88x30");
        const IDLE_52: &str = frame!("codex-idle-0.174.0-52x30");
        const IDLE_30: &str = frame!("codex-idle-0.174.0-30x30");
        const INTERRUPTED: &str = frame!("codex-interrupted-0.174.0-80x30");
        const WORKING: &str = frame!("codex-working-0.174.0-80x30");
        const REASONING: &str = frame!("codex-reasoning-0.174.0-80x30");
        const STEER: &str = frame!("codex-steer-0.174.0-80x30");
        const QUEUED: &str = frame!("codex-queued-0.174.0-80x30");
        const QUEUED_30: &str = frame!("codex-queued-0.174.0-30x40");
        const TYPED_SHORT: &str = frame!("codex-typed-short-0.174.0-80x30");
        const TYPED_WRAPPED_80: &str = frame!("codex-typed-wrapped-0.174.0-80x30");
        const TYPED_WRAPPED_52: &str = frame!("codex-typed-wrapped-0.174.0-52x30");
        const TYPED_MULTILINE: &str = frame!("codex-typed-multiline-0.174.0-80x30");
        const CHIP: &str = frame!("codex-working-draft-0.174.0-80x30");
        const HELD: &str = frame!("codex-held-startup-0.174.0-80x30");
        const HELD_BEFORE_THE_MODEL: &str = frame!("codex-held-startup-draft-0.174.0-80x30");

        fn plain(styled: &str) -> String {
            crate::sgr::plain_text(styled)
        }

        fn sol_high() -> HarnessIdentity {
            HarnessIdentity {
                model: Some("gpt-6.2-sol".to_owned()),
                effort: Some("high".to_owned()),
            }
        }

        fn identities(capture: &str, want: &HarnessIdentity, why: &str) {
            for got in [
                current_identity(capture, ToolKind::Codex),
                observed_identity(capture, ToolKind::Codex),
            ] {
                assert_eq!(&got, want, "{why}\n{capture}");
            }
        }

        fn state(capture: &str) -> Option<HarnessState> {
            read_frame(capture, ToolKind::Codex).map(|frame| frame.state)
        }

        /// A codex 0.174.0 screen: `above` over the box, `footer` under it.
        fn screen(above: &str, input: &str, footer: &str) -> String {
            let rule = "─".repeat(80);
            format!("{above}\n\n{rule}\n{input}\n{rule}\n{footer}\n")
        }

        const EMPTY: &str = "› Ask Codex to do anything";
        const FOOTER: &str = "  GPT-6.2-Sol high · ~/work\n  ← for agents · ? for shortcuts";

        #[test]
        fn an_empty_ruled_box_with_no_turn_over_it_is_idle_and_names_its_model() {
            for (name, frame) in [
                ("idle 80, the footer over two rows", IDLE_80),
                ("idle 88", IDLE_88),
                ("idle 52, braille art over the box", IDLE_52),
                ("idle 30, nothing over the box", IDLE_30),
                ("idle after an interrupted turn", INTERRUPTED),
            ] {
                let capture = plain(frame);
                assert_eq!(state(&capture), Some(HarnessState::Idle), "{name}");
                assert!(!has_human_draft(&capture, ToolKind::Codex), "{name}");
                identities(&capture, &sol_high(), name);
            }
        }

        #[test]
        fn a_turn_over_the_ruled_box_is_busy_however_codex_heads_it() {
            for (name, frame, head) in [
                (
                    "the Working row",
                    WORKING,
                    "• Working (11s • esc to interrupt)",
                ),
                (
                    "a reasoning heading",
                    REASONING,
                    "• Looking at the code. (4s • esc to interrupt)",
                ),
                (
                    "a pending steer under the Working row",
                    STEER,
                    "• Working (8s • esc to interrupt)",
                ),
                (
                    "queued follow-ups under the Working row",
                    QUEUED,
                    "• Working (10s • esc to interrupt)",
                ),
            ] {
                let capture = plain(frame);
                let frame = read_frame(&capture, ToolKind::Codex);
                assert_eq!(
                    frame.as_ref().map(|frame| frame.state),
                    Some(HarnessState::Busy),
                    "{name}"
                );
                assert_eq!(
                    frame.and_then(|frame| frame.current).as_deref(),
                    Some(head),
                    "{name}: the row the verdict is judged by"
                );
                assert!(!has_human_draft(&capture, ToolKind::Codex), "{name}");
                identities(&capture, &sol_high(), name);
            }
        }

        #[test]
        fn every_running_status_row_codex_draws_is_busy() {
            for row in [
                "• Working (1h 16m 13s • esc to interrupt)",
                "◦ Working (3s • esc to interrupt)",
                "Working (3s • esc to interrupt)",
                "• Mapping the app structure (1m 00s • ctrl+c to interrupt)",
                "• Waiting for background terminal (55m 04s • esc to interrupt) · 1 background t…",
                "• Booting MCP server: codex_tui (0s • esc to interrupt)",
                "• Working (5s • esc to interrupt)\n  └ Tip: Use /export to save your conversation.",
                "• Working (5s • esc to interrupt) · Running hook (2)\n  └ a detail row",
            ] {
                let capture = screen(row, EMPTY, FOOTER);
                assert_eq!(state(&capture), Some(HarnessState::Busy), "{row}");
            }
        }

        #[test]
        fn a_status_row_that_proves_neither_turn_nor_rest_is_no_idle_frame() {
            let cut = plain(QUEUED_30);
            assert!(cut.contains("• Working (15s • esc to inter…"), "premise");
            assert_eq!(state(&cut), None, "queued under a cut Working row");
            identities(&cut, &sol_high(), "the footer still names the model");
            for row in [
                "• Working (15s • esc to inter…",
                "• Working (1m 0…",
                "• Waiting for background ter…",
                "◦ Mapping the app structure",
                "• Reconnecting to server… (5s)",
                "• Working (1m 02s)",
                "• Working (3s)\n  └ Tip: an example",
                "• Working (3s • esc to interrupt) and more",
                "Working (1m 0…",
                "Waiting for background ter…",
            ] {
                let capture = screen(row, EMPTY, FOOTER);
                assert_eq!(state(&capture), None, "{row}");
                assert_eq!(
                    classify(&capture, ToolKind::Codex),
                    HarnessState::Unknown,
                    "{row}"
                );
                identities(&capture, &sol_high(), row);
            }
        }

        #[test]
        fn queued_input_with_no_running_row_over_it_is_no_idle_frame() {
            for preview in [
                "• Queued follow-up inputs\n  ↳ later\n    ⇧← edit last queued message",
                "• Messages to be submitted at end of turn\n  ↳ later",
                "• Messages to be submitted after next tool call (press esc to interrupt and\n  send immediately)\n  ↳ later",
                "• Messages to be submitted at end of turn\n  ↳ first\n\n• Queued follow-up inputs\n  ↳ later",
            ] {
                let quiet = screen(&format!("• Done.\n\n{preview}"), EMPTY, FOOTER);
                assert_eq!(state(&quiet), None, "{preview}");
                let running = screen(
                    &format!("• Working (2s • esc to interrupt)\n\n{preview}"),
                    EMPTY,
                    FOOTER,
                );
                assert_eq!(state(&running), Some(HarnessState::Busy), "{preview}");
            }
        }

        #[test]
        fn transcript_over_the_ruled_box_is_idle_and_judged_by_its_nearest_row() {
            for above in [
                "• Ran just test\n  └ ok",
                "• The run finished and every test passed.\n\n  Worked for 2s • 08:53",
                "▸ Worked for 1m 4s • 08:32",
                "› fix the bug",
            ] {
                let capture = screen(above, EMPTY, FOOTER);
                let frame = read_frame(&capture, ToolKind::Codex);
                assert_eq!(
                    frame.as_ref().map(|frame| frame.state),
                    Some(HarnessState::Idle),
                    "{above}"
                );
                assert_eq!(
                    frame.and_then(|frame| frame.current).as_deref(),
                    above.lines().last().map(str::trim),
                    "{above}"
                );
            }
        }

        #[test]
        fn brackets_in_a_transcript_row_make_no_status_row_of_it() {
            for above in [
                "• Fixed the failing test(s)",
                "• Renamed render(args)",
                "• Ran 3 checks (1.2s)",
                "• Press (ctrl • esc to interrupt)",
            ] {
                let capture = screen(above, EMPTY, FOOTER);
                assert_eq!(state(&capture), Some(HarnessState::Idle), "{above}");
            }
        }

        #[test]
        fn a_draft_in_the_ruled_box_is_a_human_draft_and_never_idle() {
            for (name, frame) in [
                ("one short row", TYPED_SHORT),
                ("one line wrapped over four rows", TYPED_WRAPPED_80),
                ("one line wrapped over six rows", TYPED_WRAPPED_52),
                ("empty rows and a typed rule", TYPED_MULTILINE),
                ("a paste chip mid-turn", CHIP),
                ("a turn held for startup", HELD),
            ] {
                let capture = plain(frame);
                assert_eq!(
                    classify(&capture, ToolKind::Codex),
                    HarnessState::Unknown,
                    "{name}"
                );
                assert!(has_human_draft(&capture, ToolKind::Codex), "{name}");
                identities(&capture, &HarnessIdentity::default(), name);
            }
            for input in [
                "›\n\n  bravo",
                "› Ask Codex to do anything\n  and more",
                "› Ask Codex to\n  do anything",
            ] {
                let capture = screen("• Done.", input, FOOTER);
                assert_eq!(state(&capture), None, "{input:?}");
                assert!(has_human_draft(&capture, ToolKind::Codex), "{input:?}");
            }
        }

        #[test]
        fn a_ruled_box_before_codex_draws_its_model_proves_nothing() {
            for capture in [
                plain(HELD_BEFORE_THE_MODEL),
                screen(">_ OpenAI Codex (v0.174.0)", EMPTY, "  ? for shortcuts"),
            ] {
                assert_eq!(state(&capture), None, "{capture}");
                assert!(!has_human_draft(&capture, ToolKind::Codex), "{capture}");
                identities(&capture, &HarnessIdentity::default(), "no model drawn");
            }
        }

        #[test]
        fn no_footer_word_past_the_model_and_effort_is_read_under_the_ruled_box() {
            for footer in [
                "  GPT-6.2-Sol high · /",
                "  GPT-6.2-Sol high · x\n  anything\n    at all\n  ⚠ 9",
                "  gpt-6.2-sol high · ~/w\n  · weekly\n  0% left\n  tab to queue message",
                "  GPT-6.2-Sol high · a\n  b\n  c\n  d\n  e\n  f\n  g\n  h",
            ] {
                let capture = screen("• Done.", EMPTY, footer);
                assert_eq!(state(&capture), Some(HarnessState::Idle), "{footer}");
                identities(&capture, &sol_high(), footer);
            }
        }

        /// codex 0.177.4 in Fast mode, real login, pane 199x39: the ruled box
        /// with its footer on one row and the tier word after the effort. The
        /// idle frame is the seat after it declared `done`; the busy frame is
        /// the same seat eleven seconds into a turn.
        /// Provenance: tests/fixtures/codex-composer/README.md.
        const FAST_IDLE: &str = frame!("codex-idle-fast-0.177.4-199x39");
        const FAST_BUSY: &str = frame!("codex-busy-fast-0.177.4-199x39");
        const FAST_FOOTER: &str = "GPT-6.2-Sol medium fast · ~/projects/workspace/ae · main · Context 4% used · weekly 77% left";
        const STANDARD_FOOTER: &str = "GPT-6.2-Sol medium · ~/projects/workspace/ae · main · Context 4% used · weekly 77% left";

        fn sol_medium() -> HarnessIdentity {
            HarnessIdentity {
                model: Some("gpt-6.2-sol".to_owned()),
                effort: Some("medium".to_owned()),
            }
        }

        /// `frame` with the tier word of its footer row replaced by `to`.
        fn tier_as(frame: &str, to: &str) -> String {
            let swapped = frame.replacen("medium fast", &format!("medium {to}"), 1);
            assert_ne!(swapped, frame, "{to:?} replaces the measured tier word");
            plain(&swapped)
        }

        #[test]
        fn a_fast_mode_footer_reads_like_the_standard_one() {
            assert!(
                plain(FAST_IDLE).contains(FAST_FOOTER),
                "the fixture draws the measured footer"
            );
            assert_eq!(
                parse_codex_identity(FAST_FOOTER),
                sol_medium(),
                "the tier word adds nothing to the model and the effort"
            );
            assert_eq!(
                parse_codex_identity(FAST_FOOTER),
                parse_codex_identity(STANDARD_FOOTER),
                "the standard footer names the same model and effort"
            );
        }

        #[test]
        fn a_fast_mode_seat_at_an_empty_box_is_idle_and_names_its_model() {
            let capture = plain(FAST_IDLE);
            assert_eq!(state(&capture), Some(HarnessState::Idle));
            assert_eq!(
                classify_seat(&capture, ToolKind::Codex, &Release::Unproven),
                HarnessState::Idle
            );
            assert!(!has_human_draft(&capture, ToolKind::Codex));
            identities(&capture, &sol_medium(), "fast mode, idle");
            // The same frame without the tier word is the standard seat.
            let standard = plain(&FAST_IDLE.replacen(" fast", "", 1));
            assert_eq!(state(&standard), Some(HarnessState::Idle));
            identities(&standard, &sol_medium(), "standard tier, idle");
        }

        #[test]
        fn a_fast_mode_seat_with_a_turn_running_is_busy_by_its_working_row() {
            let capture = plain(FAST_BUSY);
            let frame = read_frame(&capture, ToolKind::Codex);
            assert_eq!(
                frame.as_ref().map(|frame| frame.state),
                Some(HarnessState::Busy)
            );
            assert_eq!(
                frame.and_then(|frame| frame.current).as_deref(),
                Some("• Working (11s • esc to interrupt)"),
                "the row the verdict is judged by"
            );
            assert!(!has_human_draft(&capture, ToolKind::Codex));
            identities(&capture, &sol_medium(), "fast mode, busy");
        }

        /// codex 0.177.4 in Fast mode, real login, pane 80x23: the footer is
        /// wider than the pane, so codex wraps it over two rows and the first
        /// ends in ` ·`. The idle frame is the seat after its answer, the busy
        /// frame the same seat one second into a turn. Both are the rows from
        /// the last transcript row down.
        /// Provenance: tests/fixtures/codex-composer/README.md.
        const WRAPPED_IDLE: &str = frame!("codex-idle-fast-wrapped-0.177.4-80x23");
        const WRAPPED_BUSY: &str = frame!("codex-busy-fast-wrapped-0.177.4-80x23");

        fn astra_medium() -> HarnessIdentity {
            HarnessIdentity {
                model: Some("gpt-6.3-astra".to_owned()),
                effort: Some("medium".to_owned()),
            }
        }

        #[test]
        fn a_fast_mode_footer_wrapped_over_two_rows_reads_idle_and_busy() {
            let idle = plain(WRAPPED_IDLE);
            let busy = plain(WRAPPED_BUSY);
            assert_eq!(
                (state(&idle), state(&busy)),
                (Some(HarnessState::Idle), Some(HarnessState::Busy)),
            );
            for (name, capture, want) in [
                ("idle", &idle, HarnessState::Idle),
                ("busy", &busy, HarnessState::Busy),
            ] {
                assert_eq!(
                    classify_seat(capture, ToolKind::Codex, &Release::Unproven),
                    want,
                    "{name}"
                );
                assert!(!has_human_draft(capture, ToolKind::Codex), "{name}");
                identities(capture, &astra_medium(), name);
            }
        }

        #[test]
        fn a_wrapped_fast_mode_footer_with_any_doubt_is_never_idle() {
            // The tier word is read only from the closed list, wrapped or not.
            for to in ["turbo", "priority", "Fast", "fast2"] {
                for (name, frame) in [("idle", WRAPPED_IDLE), ("busy", WRAPPED_BUSY)] {
                    let capture = tier_as(frame, to);
                    assert_eq!(state(&capture), None, "{name}: {to}");
                    assert_eq!(
                        classify(&capture, ToolKind::Codex),
                        HarnessState::Unknown,
                        "{name}: {to}"
                    );
                    identities(&capture, &HarnessIdentity::default(), to);
                }
            }
            // A footer that is cut before the path proves no model.
            let cut = plain(WRAPPED_IDLE).replacen(
                "medium fast · ~/projects/workspace/ae · main · Context 4% used ·\n  weekly 70% left",
                "medium fast ·\n  ~/projects/workspace/ae · main · Context 4% used · weekly 70% left",
                1,
            );
            assert_ne!(cut, plain(WRAPPED_IDLE), "the cut moved the path");
            assert_eq!(state(&cut), None);
            assert_eq!(classify(&cut, ToolKind::Codex), HarnessState::Unknown);
        }

        /// codex 0.177.4 under Persistent mode and in Fast mode, real login,
        /// pane 199x39: a seat compacting its context. The footer draws the
        /// mode word `persistent` where an effort level stands, the one frame
        /// the orchestrator seat read `unknown` for days. The rows are the
        /// status row down.
        /// Provenance: tests/fixtures/codex-composer/README.md.
        const PERSISTENT_BUSY: &str = frame!("codex-busy-persistent-fast-0.177.4-199x39");

        /// The model the footer names; its effort is the mode word, which no
        /// effort level spells, so none is read.
        fn astra_no_effort() -> HarnessIdentity {
            HarnessIdentity {
                model: Some("gpt-6.3-astra".to_owned()),
                effort: None,
            }
        }

        /// The persistent frame at rest: the status block over the box is
        /// replaced by one finished answer row.
        fn persistent_idle() -> String {
            let busy = plain(PERSISTENT_BUSY);
            let rows: Vec<&str> = busy.lines().collect();
            assert!(
                rows[4].starts_with('─'),
                "the box starts under the status block"
            );
            format!("• Done.\n\n{}\n", rows[4..].join("\n"))
        }

        #[test]
        fn a_persistent_mode_footer_reads_the_frame_and_names_its_model_but_no_effort() {
            let busy = plain(PERSISTENT_BUSY);
            let frame = read_frame(&busy, ToolKind::Codex);
            assert_eq!(
                frame.as_ref().map(|frame| frame.state),
                Some(HarnessState::Busy)
            );
            assert_eq!(
                frame.and_then(|frame| frame.current).as_deref(),
                Some("• Compacting context (38s • esc to interrupt)"),
                "the row the verdict is judged by"
            );
            let idle = persistent_idle();
            assert_eq!(state(&idle), Some(HarnessState::Idle));
            for (name, capture, want) in [
                ("busy", &busy, HarnessState::Busy),
                ("idle", &idle, HarnessState::Idle),
            ] {
                assert_eq!(
                    classify_seat(capture, ToolKind::Codex, &Release::Unproven),
                    want,
                    "{name}"
                );
                assert!(!has_human_draft(capture, ToolKind::Codex), "{name}");
                identities(capture, &astra_no_effort(), name);
            }
            // The standard tier draws the same footer without the tier word.
            let standard = plain(&PERSISTENT_BUSY.replacen(" fast", "", 1));
            assert_eq!(state(&standard), Some(HarnessState::Busy));
            identities(&standard, &astra_no_effort(), "persistent, standard tier");
            assert!(
                !is_effort_word("persistent"),
                "a mode, not an effort level: the profile and picker parsers never see it"
            );
        }

        /// SYNTHETIC: no Persistent Resting frame was ever captured, so these
        /// status rows are invented, each in the shape of a status row codex
        /// draws for a turn it has not finished. Over the persistent box such a
        /// row proves a turn or proves nothing, and never reads Idle. A Resting
        /// row of any other shape is not in the grammar and needs a capture.
        #[test]
        fn synthetic_resting_rows_shaped_like_a_status_row_never_read_idle_in_a_persistent_frame() {
            let busy = plain(PERSISTENT_BUSY);
            let rest: Vec<&str> = busy.lines().skip(1).collect();
            for (row, want) in [
                (
                    "• Resting (3m 10s • esc to interrupt)",
                    Some(HarnessState::Busy),
                ),
                ("• Resting (3m 10s)", None),
                ("• Resting (3m 10s • waiting for new comments)", None),
                ("• Resting until the next check…", None),
                ("◦ Resting", None),
            ] {
                let capture = format!("{row}\n{}\n", rest.join("\n"));
                assert_eq!(state(&capture), want, "{row}");
                assert_ne!(state(&capture), Some(HarnessState::Idle), "{row}");
                assert_eq!(
                    classify(&capture, ToolKind::Codex),
                    want.unwrap_or(HarnessState::Unknown),
                    "{row}"
                );
            }
        }

        #[test]
        fn a_mode_word_that_was_not_measured_leaves_the_footer_unread() {
            for to in [
                "Persistent",
                "PERSISTENT",
                "persistent2",
                "persist",
                "infinite",
                "persistent-fast",
            ] {
                let busy =
                    plain(&PERSISTENT_BUSY.replacen("persistent fast", &format!("{to} fast"), 1));
                let idle = persistent_idle().replacen("persistent fast", &format!("{to} fast"), 1);
                for (name, capture) in [("busy", &busy), ("idle", &idle)] {
                    assert!(
                        capture.contains(&format!("{to} fast")),
                        "{name}: {to} replaces the word"
                    );
                    assert_eq!(state(capture), None, "{name}: {to}");
                    assert_eq!(
                        classify(capture, ToolKind::Codex),
                        HarnessState::Unknown,
                        "{name}: {to}"
                    );
                    // The model and the effort are read apart, as for every
                    // footer: the model is named, the unlisted word is no
                    // effort, and the frame stays unread.
                    identities(capture, &astra_no_effort(), to);
                }
            }
            // The mode word stands only where the effort stands.
            for footer in [
                "GPT-6.3-Astra medium persistent · ~",
                "GPT-6.3-Astra persistent persistent · ~",
                "GPT-6.3-Astra fast persistent · ~",
            ] {
                assert_eq!(
                    parse_codex_identity(footer),
                    HarnessIdentity::default(),
                    "{footer}"
                );
            }
        }

        #[test]
        fn the_astra_63_footer_names_its_model_exactly_as_the_closed_list_spells_it() {
            for token in ["GPT-6.3-Astra", "gpt-6.3-astra", "GpT-6.3-aStRa"] {
                let footer = format!("{token} medium fast · ~/work · main");
                assert_eq!(
                    parse_codex_identity(&footer),
                    astra_medium(),
                    "{token} is read as the id the harness takes"
                );
            }
            // No id is read by prefix, suffix or lookalike, and no sibling is
            // guessed: only a measured id is on the list.
            for token in [
                "gpt-6.3-astral",
                "gpt-6.3-astr",
                "gpt-6.3",
                "gpt-6.30-astra",
                "gpt-6.3-sol",
                "gpt-6.3-luna",
                "gpt-6.4-astra",
                "gpt-6.3-astra-healthcare",
            ] {
                let footer = format!("{token} medium fast · ~/work · main");
                assert_eq!(
                    parse_codex_identity(&footer),
                    HarnessIdentity {
                        model: None,
                        effort: Some("medium".to_owned())
                    },
                    "{token}"
                );
            }
        }

        #[test]
        fn only_a_measured_tier_word_is_read_after_the_effort() {
            for to in [
                "turbo", "priority", "flex", "Fast", "FAST", "fast2", "default",
            ] {
                for (name, frame) in [("idle", FAST_IDLE), ("busy", FAST_BUSY)] {
                    let capture = tier_as(frame, to);
                    assert_eq!(state(&capture), None, "{name}: {to}");
                    assert_eq!(
                        classify(&capture, ToolKind::Codex),
                        HarnessState::Unknown,
                        "{name}: {to}"
                    );
                    identities(&capture, &HarnessIdentity::default(), to);
                }
            }
            for footer in [
                "GPT-6.2-Sol medium fast extra · ~/w",
                "GPT-6.2-Sol medium fast fast · ~/w",
                "GPT-6.2-Sol medium fast fast",
                "GPT-6.2-Sol fast medium · ~/w",
                "GPT-6.2-Sol medium fast",
            ] {
                assert_eq!(
                    parse_codex_identity(footer),
                    HarnessIdentity::default(),
                    "{footer}"
                );
            }
        }

        #[test]
        fn only_the_ruled_box_at_the_foot_of_the_screen_is_the_composer() {
            let rule = "─".repeat(80);
            let live = screen("• Done.", EMPTY, FOOTER);
            for (why, capture) in [
                ("transcript under it", format!("{live}• Ran just test\n")),
                (
                    "a ninth footer row",
                    screen(
                        "• Done.",
                        EMPTY,
                        "  GPT-6.2-Sol high · a\n  b\n  c\n  d\n  e\n  f\n  g\n  h\n  i",
                    ),
                ),
                (
                    "no footer row on the lower rule",
                    format!("• Done.\n\n{rule}\n{EMPTY}\n{rule}\n\n{FOOTER}\n"),
                ),
                (
                    "a lower rule of another width",
                    format!("• Done.\n\n{rule}\n{EMPTY}\n{rule}─\n{FOOTER}\n"),
                ),
                (
                    "a later prompt with no box",
                    format!("{live}› Ask Codex to do anything\n"),
                ),
            ] {
                assert_eq!(state(&capture), None, "{why}\n{capture}");
                identities(&capture, &HarnessIdentity::default(), why);
            }
        }

        #[test]
        fn a_modal_over_the_ruled_box_proves_no_state() {
            let capture = screen(
                "Allow command? Press enter to confirm or esc to cancel",
                EMPTY,
                FOOTER,
            );
            assert_eq!(state(&capture), None);
            assert!(!has_human_draft(&capture, ToolKind::Codex));
            identities(&capture, &HarnessIdentity::default(), "a modal");
        }
    }

    /// Frames the real codex 0.174.0 and 0.173.0 drew against a stub model on a
    /// private tmux server, as plain text: the state each one proves is held to
    /// what codex was doing when it was captured.
    /// Provenance: tests/fixtures/harness-state/README.md.
    mod streaming {
        use super::super::{
            HarnessIdentity, HarnessState, classify, current_identity, has_human_draft,
            observed_identity, read_frame,
        };
        use crate::tool::ToolKind;

        macro_rules! frame {
            ($name:literal) => {
                include_str!(concat!(
                    "../../tests/fixtures/harness-state/",
                    $name,
                    ".txt"
                ))
            };
        }

        const BLANK_80: &str = frame!("codex-stream-blank-0.174.0-80w");
        const BLANK_28: &str = frame!("codex-stream-blank-0.174.0-28w");
        const RULED_80: &str = frame!("codex-stream-ruled-0.174.0-80w");
        const RULED_28: &str = frame!("codex-stream-ruled-0.174.0-28w");
        const IDLE_BLANK: &str = frame!("codex-idle-blank-0.174.0-80w");

        fn sol_high() -> HarnessIdentity {
            HarnessIdentity {
                model: Some("gpt-6.2-sol".to_owned()),
                effort: Some("high".to_owned()),
            }
        }

        fn identities(capture: &str, want: &HarnessIdentity, why: &str) {
            for got in [
                current_identity(capture, ToolKind::Codex),
                observed_identity(capture, ToolKind::Codex),
            ] {
                assert_eq!(&got, want, "{why}\n{capture}");
            }
        }

        fn state(capture: &str) -> Option<HarnessState> {
            read_frame(capture, ToolKind::Codex).map(|frame| frame.state)
        }

        fn busy_by_the_hint(capture: &str, hint: &str, why: &str) {
            let frame = read_frame(capture, ToolKind::Codex);
            assert_eq!(
                frame.as_ref().map(|frame| frame.state),
                Some(HarnessState::Busy),
                "{why}"
            );
            assert_eq!(
                frame.and_then(|frame| frame.current).as_deref(),
                Some(hint),
                "{why}: the row the verdict is judged by"
            );
            assert!(!has_human_draft(capture, ToolKind::Codex), "{why}");
            identities(capture, &sol_high(), why);
        }

        #[test]
        fn a_streaming_answer_on_the_blank_row_layout_is_busy_by_its_interrupt_hint() {
            busy_by_the_hint(BLANK_80, "← for agents · esc to interrupt", "80 wide");
            busy_by_the_hint(BLANK_28, "esc to interrupt", "28 wide, no agents label");
        }

        #[test]
        fn a_streaming_answer_under_the_ruled_box_is_busy_not_idle() {
            busy_by_the_hint(RULED_80, "← for agents · esc to interrupt", "80 wide");
            busy_by_the_hint(RULED_28, "esc to interrupt", "28 wide, no agents label");
        }

        #[test]
        fn a_blank_row_frame_with_no_interrupt_hint_proves_no_state() {
            for (name, capture) in [
                ("0.174.0 working", frame!("codex-working-blank-0.174.0-80w")),
                (
                    "0.174.0 reasoning heading",
                    frame!("codex-reasoning-blank-0.174.0-80w"),
                ),
                (
                    "0.174.0 queued follow-up",
                    frame!("codex-queued-blank-0.174.0-80w"),
                ),
                (
                    "0.174.0 pending steer during startup",
                    frame!("codex-steer-pending-blank-0.174.0-80w"),
                ),
                (
                    "0.174.0 MCP startup",
                    frame!("codex-startup-mcp-blank-0.174.0-80w"),
                ),
                ("0.174.0 idle", IDLE_BLANK),
                (
                    "0.174.0 idle after an interrupted turn",
                    frame!("codex-idle-blank-warning-0.174.0-80w"),
                ),
                (
                    "0.173.0 streaming, drawn as its idle frame",
                    frame!("codex-stream-blank-0.173.0-80w"),
                ),
                (
                    "0.173.0 idle with composer rows left wide",
                    frame!("codex-idle-blank-padded-0.173.0-100w"),
                ),
            ] {
                assert_eq!(
                    classify(capture, ToolKind::Codex),
                    HarnessState::Unknown,
                    "{name}"
                );
                assert!(!has_human_draft(capture, ToolKind::Codex), "{name}");
                identities(capture, &sol_high(), name);
            }
        }

        #[test]
        fn only_codexs_own_interrupt_hint_row_is_one() {
            for (row, hint) in [
                ("  esc to interrupt", true),
                ("  ← for agents · esc to interrupt", true),
                ("  ← for agents · esc twice to interrupt", true),
                ("  ⌃x a to interrupt", true),
                (
                    "  f12 to interrupt                    ⚠ 1 warning · f2 to view",
                    true,
                ),
                ("  ← for agents · esc to interrupt · 98% context left", true),
                ("  ← for agents · ? for shortcuts", false),
                ("  ← for agents", false),
                ("  to interrupt", false),
                ("   to interrupt", false),
                ("  esc to interrupted", false),
                ("  esc to interrupt)", false),
                ("  press the esc to interrupt", false),
                ("  S:done · esc to interrupt", false),
                ("  ← for agents esc to interrupt", false),
                ("esc to interrupt", false),
                ("    esc to interrupt", false),
                ("• Working (3s • esc to interrupt)", false),
            ] {
                assert_eq!(super::super::codex_interrupt_hint(row), hint, "{row:?}");
            }
        }

        #[test]
        fn an_interrupt_hint_that_is_not_the_foot_of_a_codex_frame_proves_no_turn() {
            let rule = "─".repeat(80);
            let footer = "  GPT-6.2-Sol high · ~/work";
            let prompt = "› Ask Codex to do anything";
            let hint = "  ← for agents · esc to interrupt";
            for (why, capture) in [
                (
                    "transcript under it",
                    format!("{}\n• Ran just test\n", BLANK_80.trim_end()),
                ),
                ("a second placeholder", format!("{prompt}\n\n{BLANK_80}")),
                (
                    "a draft in the composer",
                    BLANK_80.replace(prompt, "› fix the bug"),
                ),
                (
                    "no blank row under the composer",
                    format!("{prompt}\n{footer}\n{hint}\n"),
                ),
                ("no footer", format!("{prompt}\n\n{hint}\n")),
                (
                    "a modal over the composer",
                    format!(
                        "Allow command? Press enter to confirm or esc to cancel\n\n{prompt}\n\n{footer}\n{hint}\n"
                    ),
                ),
            ] {
                assert_eq!(state(&capture), None, "{why}\n{capture}");
            }
            for (why, capture) in [
                (
                    "quoted over the box",
                    format!("• Done.\n{hint}\n\n{rule}\n{prompt}\n{rule}\n{footer}\n"),
                ),
                (
                    "a footer row over the idle hint",
                    format!(
                        "• Done.\n\n{rule}\n{prompt}\n{rule}\n{footer}\n{hint}\n  ← for agents · ? for shortcuts\n"
                    ),
                ),
                (
                    "a footer title that reads past the key",
                    format!(
                        "• Done.\n\n{rule}\n{prompt}\n{rule}\n{footer}\n  How to interrupt a turn\n  ← for agents · ? for shortcuts\n"
                    ),
                ),
            ] {
                assert_eq!(
                    state(&capture),
                    Some(HarnessState::Idle),
                    "{why}\n{capture}"
                );
            }
        }

        mod proven_release {
            use super::super::super::{
                HarnessState, Release, classify, classify_seat, codex_interrupt_bound, read_frame,
                read_frame_seat,
            };
            use crate::tool::ToolKind;

            fn current(release: &str) -> Release {
                Release::Current(release.to_owned())
            }

            #[test]
            fn the_floor_is_numeric_build_metadata_ignored_and_a_prerelease_below_its_core() {
                for (release, proven) in [
                    ("0.174.0", true),
                    ("0.174.0+build.1", true),
                    ("0.174.1", true),
                    ("0.175.0", true),
                    ("0.175.0-rc.1", true),
                    ("0.1000.0", true),
                    ("1.0", true),
                    ("0.174.0.1", true),
                    ("0.174", true),
                    ("0.174.0-rc.1", false),
                    ("0.174.0-rc.1+build.2", false),
                    ("0.173.9", false),
                    ("0.173.99999", false),
                    ("0.99.9", false),
                    ("0.17.4", false),
                    ("0.173", false),
                    ("unknown timeout", false),
                    ("0.174.x", false),
                    ("", false),
                ] {
                    assert_eq!(current(release).blank_idle_proven(), proven, "{release}");
                }
                assert!(!Release::Unproven.blank_idle_proven());
                assert_eq!(Release::default(), Release::Unproven);
            }

            #[test]
            fn a_proven_current_release_reads_the_blank_row_composer_at_rest_idle() {
                for (name, capture) in [
                    ("idle", super::IDLE_BLANK),
                    (
                        "idle after an interrupted turn, warning cell",
                        frame!("codex-idle-blank-warning-0.174.0-80w"),
                    ),
                ] {
                    assert_eq!(
                        classify(capture, ToolKind::Codex),
                        HarnessState::Unknown,
                        "{name}: unproven stays unread"
                    );
                    for release in [
                        Release::Unproven,
                        current("0.173.0"),
                        current("0.174.0-rc.1"),
                    ] {
                        assert_eq!(
                            classify_seat(capture, ToolKind::Codex, &release),
                            HarnessState::Unknown,
                            "{name}: {release:?}"
                        );
                    }
                    for release in ["0.174.0", "0.174.0+build.1", "0.175.0"] {
                        let frame = read_frame_seat(capture, ToolKind::Codex, &current(release));
                        assert_eq!(
                            frame.as_ref().map(|frame| frame.state),
                            Some(HarnessState::Idle),
                            "{name}: {release}"
                        );
                        assert_eq!(frame.and_then(|frame| frame.current), None, "{name}");
                    }
                }
            }

            #[test]
            fn only_the_owners_last_override_to_a_measured_key_binds_the_interrupt() {
                const KEY: &str = "tui.keymap.chat.interrupt_turn";
                let argv = |words: &str| -> Vec<String> {
                    std::iter::once("codex")
                        .chain(words.split(' ').filter(|word| !word.is_empty()))
                        .map(str::to_owned)
                        .collect()
                };
                for words in [
                    format!("-c {KEY}=esc"),
                    format!("-c {KEY}=f12"),
                    format!("-c {KEY}=[] -c {KEY}=esc"),
                    format!("-m gpt -c {KEY}=esc -c model_reasoning_effort=high resume L1"),
                    format!("-c tui.keymap.chat={{}} -c {KEY}=esc"),
                    format!("-c {KEY}=esc -c tui.keymap.chatx=1 -- prompt"),
                ] {
                    assert!(codex_interrupt_bound(&argv(&words)), "{words}");
                }
                for words in [
                    String::new(),
                    format!("-c {KEY}=[]"),
                    format!("-c {KEY}=f11"),
                    format!("-c {KEY}=Esc"),
                    // Only the agreed two-word pair proves: other spellings only shadow.
                    format!("--config {KEY}=esc"),
                    format!("--config={KEY}=f12"),
                    format!("-c{KEY}=esc"),
                    format!("-c={KEY}=esc"),
                    format!("-c {KEY}=[\"esc\"]"),
                    format!("-c {KEY}"),
                    "-c".to_owned(),
                    format!("-c {KEY}=esc -c"),
                    // A later override shadows, in every accepted spelling.
                    format!("-c {KEY}=esc -c {KEY}=[]"),
                    format!("-c {KEY}=esc -c{KEY}=[]"),
                    format!("-c {KEY}=esc --config {KEY}=[]"),
                    format!("-c {KEY}=esc --config={KEY}=[]"),
                    format!("-c {KEY}=esc -c {KEY}=f11"),
                    // So does a later override of any table that holds the key.
                    format!("-c {KEY}=esc -c tui.keymap.chat={{}}"),
                    format!("-c {KEY}=esc -c tui.keymap={{}}"),
                    format!("-c {KEY}=esc -c tui={{}}"),
                    format!("-c {KEY}=esc -c=tui.keymap.chat={{}}"),
                    format!("-c {KEY}=esc -ctui={{}}"),
                    format!("-c {KEY}=esc --config=tui.keymap={{}}"),
                    format!("-c {KEY}=esc -c={KEY}=[]"),
                    format!("-c {KEY}=esc -c tui.keymap.chat"),
                    // Any other word naming the key is a doubt.
                    format!("-c {KEY}=esc -c tui.keymap.chat.interrupt_turn_x=1"),
                    format!("-c {KEY}=esc -c \"{KEY}\"=[]"),
                    format!("-c {KEY}=esc prompt-{KEY}"),
                    format!("-c {KEY}=esc -- {KEY}"),
                    format!("-- -c {KEY}=esc"),
                ] {
                    assert!(!codex_interrupt_bound(&argv(&words)), "{words}");
                }
                assert!(
                    !codex_interrupt_bound(&[
                        "codex".to_owned(),
                        "-c".to_owned(),
                        format!(" {KEY}=esc"),
                    ]),
                    "a padded key shadows and binds nothing"
                );
                assert!(!codex_interrupt_bound(&[]), "no argv");
                assert!(
                    !codex_interrupt_bound(&[format!("-c {KEY}=esc")]),
                    "the program word is never an option"
                );
            }

            #[test]
            fn a_narrow_pane_without_the_shortcuts_half_is_no_composer_at_rest() {
                let release = current("0.174.0");
                // 28 columns at rest: the whole placeholder over the agents label alone.
                let idle = frame!("codex-idle-blank-0.174.0-28w");
                assert!(
                    idle.contains("› Ask Codex to do anything"),
                    "whole placeholder"
                );
                assert_eq!(
                    classify_seat(idle, ToolKind::Codex, &release),
                    HarnessState::Unknown,
                    "narrow idle"
                );
                // The same frame with the whole hint row reads Idle: only the
                // whole-hint guard holds the narrow frame.
                let whole =
                    idle.replace("  ← for agents   \n", "  ← for agents · ? for shortcuts\n");
                assert_ne!(whole, idle, "the hint row was replaced");
                assert_eq!(
                    classify_seat(&whole, ToolKind::Codex, &release),
                    HarnessState::Idle,
                    "control"
                );
                // 18 columns while an answer streams with Esc bound: codex drops
                // the interrupt hint and draws the agents label alone.
                assert_eq!(
                    classify_seat(
                        frame!("codex-stream-blank-0.174.0-18w"),
                        ToolKind::Codex,
                        &release
                    ),
                    HarnessState::Unknown,
                    "narrow stream"
                );
            }

            #[test]
            fn a_proven_release_leaves_every_running_and_unread_frame_as_it_was() {
                let release = current("0.174.0");
                for (name, capture) in [
                    ("working", frame!("codex-working-blank-0.174.0-80w")),
                    ("reasoning", frame!("codex-reasoning-blank-0.174.0-80w")),
                    ("queued", frame!("codex-queued-blank-0.174.0-80w")),
                    ("steer", frame!("codex-steer-pending-blank-0.174.0-80w")),
                    ("mcp startup", frame!("codex-startup-mcp-blank-0.174.0-80w")),
                    ("stream 80", super::BLANK_80),
                    ("stream 28", super::BLANK_28),
                    ("ruled stream 80", super::RULED_80),
                    ("ruled stream 28", super::RULED_28),
                ] {
                    assert_eq!(
                        read_frame_seat(capture, ToolKind::Codex, &release),
                        read_frame(capture, ToolKind::Codex),
                        "{name}"
                    );
                }
                // The idle frame with a running turn's row added above its
                // composer is no composer at rest.
                let idle = super::IDLE_BLANK;
                let composer = idle.find("› Ask Codex").expect("placeholder row");
                let control = format!(
                    "{}  The answer's last line.\n\n{}",
                    &idle[..composer],
                    &idle[composer..]
                );
                assert_eq!(
                    classify_seat(&control, ToolKind::Codex, &release),
                    HarnessState::Idle,
                    "a transcript row in the same place keeps the composer at rest"
                );
                let lossy = control.replace("last line", "last \u{fffd}ine");
                assert_eq!(
                    classify_seat(&lossy, ToolKind::Codex, &release),
                    HarnessState::Unknown,
                    "a capture that did not decode exactly opens no new reading"
                );
                for row in [
                    "• Working (3s • esc to interrupt)",
                    "◦ Working (3s • esc to interrupt)",
                    "• Queued follow-up inputs",
                    "• Messages to be submitted after next tool call (press esc to interrupt and send",
                    "◦ Working (12s • esc to…",
                    "• Starting MCP servers (1/2): slowboot (0s • esc to interrupt)",
                ] {
                    let capture = format!("{}{row}\n\n{}", &idle[..composer], &idle[composer..]);
                    assert_eq!(
                        classify_seat(&capture, ToolKind::Codex, &release),
                        HarnessState::Unknown,
                        "{row}"
                    );
                }
                // Another tool's frame is never read by the codex release.
                assert_eq!(
                    classify_seat(idle, ToolKind::Claude, &release),
                    classify(idle, ToolKind::Claude)
                );
            }
        }
    }

    #[test]
    fn the_effort_vocabulary_is_closed_and_published() {
        for word in ["low", "medium", "high", "xhigh", "max", "ultra"] {
            assert!(is_effort_word(word), "{word}");
        }
        for word in ["", "LOW", "lowest", "med", "xxhigh", "max "] {
            assert!(!is_effort_word(word), "{word:?}");
        }
        assert_eq!(
            "medium".len(),
            6,
            "the widest effort word, which is what the fact's cap and the \
             picker's column are sized to"
        );
    }

    mod staged {
        use super::super::{PersistentFooter, Staged};

        /// The reads as codex 0.177.4 draws its footer.
        fn codex_staged(capture: &str) -> Option<Staged> {
            super::super::codex_staged(capture, PersistentFooter::Plain)
        }

        fn codex_running_empty(capture: &str) -> bool {
            super::super::codex_running_empty(capture, PersistentFooter::Plain)
        }

        /// The reads as codex 0.178.0 draws its footer.
        fn cell_staged(capture: &str) -> Option<Staged> {
            super::super::codex_staged(capture, PersistentFooter::Cell)
        }

        fn cell_running_empty(capture: &str) -> bool {
            super::super::codex_running_empty(capture, PersistentFooter::Cell)
        }

        /// A measured frame as `capture-pane -p` prints it.
        macro_rules! frame {
            ($name:literal) => {
                crate::sgr::plain_text(styled!($name))
            };
        }

        /// A measured frame as `capture-pane -e` prints it.
        macro_rules! styled {
            ($name:literal) => {
                include_str!(concat!(
                    "../../tests/fixtures/codex-composer/",
                    $name,
                    ".esc"
                ))
            };
        }

        #[test]
        fn a_measured_staged_draft_reads_working_while_the_turn_runs_and_idle_after() {
            for (name, frame, want) in [
                (
                    "working 80x30",
                    frame!("codex-working-draft-framed-0.177.4-80x30"),
                    Some(Staged::Working),
                ),
                (
                    "working 199x39",
                    frame!("codex-working-draft-framed-0.177.4-199x39"),
                    Some(Staged::Working),
                ),
                (
                    "persistent fast",
                    frame!("codex-working-draft-framed-persistent-fast-0.177.4-199x39"),
                    Some(Staged::Working),
                ),
                (
                    "idle after the turn",
                    frame!("codex-idle-draft-framed-0.177.4-80x30"),
                    Some(Staged::Idle),
                ),
                (
                    "an empty box in a running turn",
                    frame!("codex-working-0.177.4-80x30"),
                    None,
                ),
                (
                    "the box emptied by the Enter",
                    frame!("codex-steered-0.177.4-80x30"),
                    None,
                ),
                (
                    "a compacting seat",
                    frame!("codex-busy-persistent-fast-0.177.4-199x39"),
                    None,
                ),
                (
                    "an idle seat",
                    frame!("codex-idle-fast-0.177.4-199x39"),
                    None,
                ),
            ] {
                assert_eq!(codex_staged(&frame), want, "{name}");
            }
            for (name, styled, want) in [
                (
                    "working",
                    styled!("codex-working-draft-framed-0.177.4-80x30"),
                    Staged::Working,
                ),
                (
                    "idle",
                    styled!("codex-idle-draft-framed-0.177.4-80x30"),
                    Staged::Idle,
                ),
            ] {
                assert_eq!(
                    codex_staged(styled),
                    Some(want),
                    "the styled {name} capture"
                );
            }
        }

        /// Only a Working row over a box with no queue hint reads as a turn
        /// running over an empty box: compaction, a staged draft, the end of a
        /// turn and an idle seat do not.
        #[test]
        fn a_running_turn_over_an_empty_box_reads_only_from_the_working_row() {
            for (name, frame, want) in [
                ("working", styled!("codex-working-0.177.4-80x30"), true),
                (
                    "a background terminal",
                    styled!("codex-working-background-0.177.4-80x30"),
                    true,
                ),
                (
                    "persistent fast",
                    styled!("codex-working-persistent-fast-0.177.4-199x39"),
                    true,
                ),
                (
                    "compacting",
                    styled!("codex-busy-persistent-fast-0.177.4-199x39"),
                    false,
                ),
                (
                    "a staged draft",
                    styled!("codex-working-draft-framed-0.177.4-80x30"),
                    false,
                ),
                (
                    "the turn ended",
                    styled!("codex-idle-draft-framed-0.177.4-80x30"),
                    false,
                ),
                ("idle", styled!("codex-idle-fast-0.177.4-199x39"), false),
            ] {
                assert_eq!(codex_running_empty(frame), want, "{name}");
            }
            let resting = styled!("codex-working-0.177.4-80x30").replacen("Working", "Resting", 1);
            assert!(!codex_running_empty(&resting), "another status row");
        }

        /// codex 0.178.0 draws the Persistent cell where 0.177.4 draws the queue
        /// hint: each measured frame reads under its own release's rule alone.
        #[test]
        fn a_persistent_frame_reads_only_by_its_own_releases_footer() {
            for (name, frame, cell, plain) in [
                (
                    "normal",
                    styled!("codex-working-draft-framed-0.178.0-80x30"),
                    Some(Staged::Working),
                    Some(Staged::Working),
                ),
                (
                    "timed",
                    styled!("codex-working-draft-framed-persistent-fast-0.178.0-199x39"),
                    Some(Staged::Working),
                    None,
                ),
                (
                    "timed 80x30",
                    styled!("codex-working-draft-framed-persistent-0.178.0-80x30"),
                    Some(Staged::Working),
                    None,
                ),
                (
                    "sleeping",
                    styled!("codex-sleeping-draft-framed-persistent-0.178.0-199x39"),
                    Some(Staged::Working),
                    None,
                ),
                (
                    "ended",
                    styled!("codex-idle-draft-framed-persistent-0.178.0-199x39"),
                    Some(Staged::Idle),
                    None,
                ),
                (
                    "0.177.4",
                    styled!("codex-working-draft-framed-persistent-fast-0.177.4-199x39"),
                    None,
                    Some(Staged::Working),
                ),
            ] {
                assert_eq!(cell_staged(frame), cell, "{name}, 0.178.0");
                assert_eq!(codex_staged(frame), plain, "{name}, 0.177.4");
            }
            for (name, frame, cell, plain) in [
                ("normal", styled!("codex-working-0.178.0-80x30"), true, true),
                (
                    "timed",
                    styled!("codex-working-persistent-fast-0.178.0-199x39"),
                    true,
                    false,
                ),
                (
                    "sleeping",
                    styled!("codex-sleeping-persistent-0.178.0-199x39"),
                    true,
                    false,
                ),
                (
                    "0.177.4",
                    styled!("codex-working-persistent-fast-0.177.4-199x39"),
                    false,
                    true,
                ),
                (
                    "a goal",
                    styled!("codex-working-goal-0.177.4-199x39"),
                    false,
                    false,
                ),
                (
                    "Plan mode",
                    styled!("codex-working-plan-0.177.4-199x39"),
                    false,
                    false,
                ),
                (
                    "a side view",
                    styled!("codex-side-main-0.177.4-100x30"),
                    false,
                    false,
                ),
            ] {
                assert_eq!(cell_running_empty(frame), cell, "{name}, 0.178.0");
                assert_eq!(codex_running_empty(frame), plain, "{name}, 0.177.4");
            }
        }

        /// One cell changed in a measured Persistent frame.
        #[test]
        fn only_a_measured_persistent_cell_stands_for_a_running_turn() {
            let staged = frame!("codex-working-draft-framed-persistent-fast-0.178.0-199x39");
            let empty = frame!("codex-working-persistent-fast-0.178.0-199x39");
            let (drawn, shown) = ("∞ Persistent (4s)", "∞ Persistent (3s)");
            assert!(
                staged.contains(drawn) && empty.contains(shown),
                "SETUP: the measured cells"
            );
            for (cell, reads) in [
                ("∞ Persistent (59s)", true),
                ("∞ Persistent (1m 05s)", true),
                ("∞ Persistent (1h 02m 05s)", true),
                ("∞ Sleeping", true),
                ("∞ Persistent", false),
                ("∞ Persistent ()", false),
                ("∞ Persistent (soon)", false),
                ("∞ Persistent (4s", false),
                ("∞ Sleeping (4s)", false),
                ("Pursuing goal (4s)", false),
            ] {
                let row = staged.replacen(drawn, cell, 1);
                assert_eq!(
                    cell_staged(&row),
                    reads.then_some(Staged::Working),
                    "{cell}"
                );
                let row = empty.replacen(shown, cell, 1);
                assert_eq!(cell_running_empty(&row), reads, "{cell}, empty box");
            }
            let other = staged.replacen("persistent fast", "medium fast", 1);
            assert_eq!(cell_staged(&other), None, "a cell outside the mode");
            let other = empty.replacen("persistent fast", "medium fast", 1);
            assert!(
                !cell_running_empty(&other),
                "a cell outside the mode, empty box"
            );
        }

        /// The footer under an ended turn: only what was measured there reads, and
        /// the bare Persistent cell exactly where its release and mode draw it.
        #[test]
        fn an_ended_turn_reads_only_over_the_cells_measured_there() {
            let persistent = frame!("codex-idle-draft-framed-persistent-0.178.0-199x39");
            let measured = persistent.trim_end().lines().last().expect("a footer row");
            assert!(
                measured.contains("∞ Persistent · ⚠ 1 warning"),
                "SETUP: the cell row"
            );
            let medium =
                persistent.replacen("GPT-6.3-Astra persistent · ", "GPT-6.3-Astra medium · ", 1);
            assert_ne!(medium, persistent, "SETUP: the mode in the head");
            // Read with the cell, read without one.
            for (cells, with, without) in [
                ("∞ Persistent · ⚠ 1 warning · f2 to view", true, false),
                ("∞ Persistent", true, false),
                ("⚠ 2 warnings · f2 to view", false, true),
                ("", false, true),
                ("∞ Persistent (4s) · ⚠ 1 warning · f2 to view", false, false),
                ("∞ Sleeping · ⚠ 1 warning · f2 to view", false, false),
                ("∞ Persistent (4s)", false, false),
                ("∞ Sleeping", false, false),
                ("∞ Persistent (4s) · ⚠ 1 · f2", false, false),
                ("∞ Sleeping · ⚠ 1 · f2", false, false),
                ("∞ Persistent (4s) · ⚠ 1", false, false),
                ("∞ Sleeping · ⚠ 1", false, false),
                ("∞ Persistent · ⚠ 1 · f2", false, false),
                ("⚠ 1", false, false),
                ("Plan mode", false, false),
                ("Plan mode · ⚠ 1 warning · f2 to view", false, false),
                ("Goal paused (/goal resume)", false, false),
                ("tab to queue message", false, false),
                ("tab to queue message · Plan mode", false, false),
                ("a row ae does not know", false, false),
            ] {
                let idle = |reads: bool| reads.then_some(Staged::Idle);
                for row in [
                    format!("{cells:>198}"),
                    format!("{cells:>120}"),
                    format!("  {cells}"),
                ] {
                    let other = persistent.replacen(measured, &row, 1);
                    assert_eq!(
                        cell_staged(&other),
                        idle(with),
                        "{row:?}, 0.178.0 persistent"
                    );
                    assert_eq!(
                        codex_staged(&other),
                        idle(without),
                        "{row:?}, 0.177.4 persistent"
                    );
                    let other = medium.replacen(measured, &row, 1);
                    assert_eq!(
                        cell_staged(&other),
                        idle(without),
                        "{row:?}, 0.178.0 medium"
                    );
                    assert_eq!(
                        codex_staged(&other),
                        idle(without),
                        "{row:?}, 0.177.4 medium"
                    );
                }
            }
        }

        /// A footer head that needs two rows: the second one reads only when its
        /// first word did not fit on the first, and never as a label of codex's.
        #[test]
        fn a_wrapped_footer_head_reads_and_a_label_in_its_place_does_not() {
            let frame = frame!("codex-idle-draft-framed-0.177.4-80x30");
            let wrapped = "  work · start the long task";
            let head =
                "  GPT-6.3-Astra medium · /private/tmp/probe/0000000000000000000/scratchpad/p0h/";
            assert_eq!(
                frame.trim_end().lines().last(),
                Some(wrapped),
                "SETUP: the measured wrap"
            );
            assert!(frame.contains(head), "SETUP: the measured head");
            assert_eq!(codex_staged(&frame), Some(Staged::Idle));
            for label in [
                "∞ Persistent (4s)",
                "∞ Sleeping · ⚠ 1 · f2",
                "⚠ 1 · f2",
                "Plan mode",
                "Plan mode (shift + tab to cycle)",
                "Pursuing goal (4s)",
                "Goal paused (/goal resume)",
                "IDE context",
                "Shell mode",
                "INSERT",
                "Side from main thread",
                "⌃/ for side",
                "esc to interrupt",
                "tab to queue message",
                "tab to queue message · Plan mode",
                "100% context left",
            ] {
                for row in [
                    format!("  {label}"),
                    format!("   {label}"),
                    format!("{label:>79}"),
                ] {
                    let other = frame.replacen(wrapped, &row, 1);
                    assert_eq!(codex_staged(&other), None, "{row:?}");
                }
            }
            for (above, reads) in [(78, true), (76, true), (75, false), (40, false)] {
                let other = frame.replacen(
                    head,
                    &format!("{:x<above$}", "  GPT-6.3-Astra medium · /"),
                    1,
                );
                let want = reads.then_some(Staged::Idle);
                assert_eq!(
                    codex_staged(&other),
                    want,
                    "`work` after a row of {above} cells"
                );
            }
            // After a head that fills the pane every word wraps, so a hint row of
            // codex's is refused by its own words alone.
            let full = format!("{:x<80}", "  GPT-6.3-Astra medium · /");
            let full = frame.replacen(head, &full, 1);
            assert_eq!(codex_staged(&full), Some(Staged::Idle), "a full head");
            for hint in [
                "? for shortcuts",
                "← for agents",
                "← for agents · ? for shortcuts",
                "tab to queue message",
            ] {
                let other = full.replacen(wrapped, &format!("  {hint}"), 1);
                assert_eq!(codex_staged(&other), None, "{hint:?} under a full head");
            }
            let indented = frame.replacen(wrapped, "   work · start the long task", 1);
            assert_eq!(codex_staged(&indented), None, "three cells in");
            for row in [
                "  work · Plan mode",
                "  work · start · Goal paused (/goal resume)",
                "  work · start  Plan mode",
            ] {
                let other = frame.replacen(wrapped, row, 1);
                assert_eq!(codex_staged(&other), None, "{row:?}");
            }
            // 100 characters in 27 cells, and characters ae does not count on.
            for mark in [
                '\u{301}', '\u{200d}', '\u{200b}', '\u{2060}', '\u{ad}', '\u{fe0f}', '\u{1160}',
            ] {
                let marks = format!(
                    "  GPT-6.3-Astra medium · /a{}",
                    String::from(mark).repeat(73)
                );
                let other = frame.replacen(head, &marks, 1);
                assert_eq!(
                    codex_staged(&other),
                    None,
                    "{mark:?} fills no cell for sure"
                );
            }
            let umlauts = format!("  GPT-6.3-Astra medium · /{}", "ü".repeat(52));
            let other = frame.replacen(head, &umlauts, 1);
            assert_eq!(
                codex_staged(&other),
                Some(Staged::Idle),
                "letters of one cell"
            );
        }

        /// codex draws an input mode on a row of its own over its hint when both do
        /// not fit on one: every footer row counts, before the paste and after it.
        #[test]
        fn a_label_between_the_head_and_the_last_row_reads_nothing() {
            let empty = frame!("codex-working-0.178.0-80x30");
            let staged = frame!("codex-working-draft-framed-0.178.0-80x30");
            let cell = frame!("codex-working-draft-framed-persistent-0.178.0-80x30");
            assert!(cell_running_empty(&empty), "SETUP: the measured empty box");
            assert_eq!(cell_staged(&staged), Some(Staged::Working), "SETUP");
            assert_eq!(cell_staged(&cell), Some(Staged::Working), "SETUP");
            let split = |frame: &str, row: &str| {
                let (over, last) = frame.trim_end().rsplit_once('\n').expect("a last row");
                format!("{over}\n{row}\n{last}\n")
            };
            for label in [
                "Plan mode",
                "Shell mode",
                "INSERT",
                "⌃/ for side",
                "a row ae does not know",
            ] {
                for row in [format!("  {label}"), format!("{label:>79}")] {
                    assert!(
                        !cell_running_empty(&split(&empty, &row)),
                        "{row:?}, empty box"
                    );
                    assert_eq!(
                        cell_staged(&split(&staged, &row)),
                        None,
                        "{row:?}, the hint"
                    );
                    assert_eq!(cell_staged(&split(&cell, &row)), None, "{row:?}, the cell");
                }
            }
        }

        /// The right side of the empty box's row: codex's warning as measured, and
        /// nothing else.
        #[test]
        fn only_the_warning_may_stand_beside_the_labels_of_an_empty_box() {
            let frame = frame!("codex-working-0.178.0-80x30");
            let (labels, warning) = ("← for agents · ? for shortcuts", "⚠ 1 warning · f2 to view");
            assert!(
                frame.contains(labels) && frame.contains(warning),
                "SETUP: the measured row"
            );
            for (cell, reads) in [
                ("⚠ 12 warnings · f2 to view", true),
                ("⚠ 1 warning · /warnings to view", false),
                ("⚠ 1 · f2", false),
                ("⚠ 1", false),
                ("", true),
                ("⚠ 1 warnings · f2 to view", false),
                ("⚠ 2 warnings", false),
                ("⚠ warning · f2 to view", false),
                ("⚠ 1 warning · f2 to view · Plan mode", false),
                ("Plan mode · ⚠ 1 warning · f2 to view", false),
                ("IDE context", false),
            ] {
                let row = frame.replacen(warning, cell, 1);
                assert_eq!(cell_running_empty(&row), reads, "{cell:?}");
                assert_eq!(codex_running_empty(&row), reads, "{cell:?}, 0.177.4");
            }
            for (left, reads) in [
                ("← for agents", true),
                ("? for shortcuts", true),
                ("← for agents · ? for shortcuts · ⌃/ for side", false),
                ("← for agents · esc to interrupt", false),
                ("tab to queue message", false),
            ] {
                let row = frame.replacen(labels, left, 1);
                assert_eq!(cell_running_empty(&row), reads, "{left}");
            }
        }

        /// One row changed in a measured frame: only codex's own spellings read.
        #[test]
        fn every_other_row_over_or_under_the_box_reads_nothing() {
            let busy = frame!("codex-working-draft-framed-0.177.4-80x30");
            let idle = frame!("codex-idle-draft-framed-0.177.4-80x30");
            let working = "• Working (8s • esc to interrupt)";
            let done = "  Worked for 3s • 21:20";
            assert!(
                busy.contains(working) && idle.contains(done),
                "the measured rows"
            );
            for (row, want) in [
                (
                    "• Working (8s • esc to interrupt) · 1 background terminal running · /ps to view…",
                    Some(Staged::Working),
                ),
                ("• Working (8s • esc to interrupt) and more", None),
                ("• Working (8s)", None),
                ("• Compacting context (8s • esc to interrupt)", None),
                ("  • Working (8s • esc to interrupt)", None),
            ] {
                let frame = busy.replacen(working, row, 1);
                assert_eq!(codex_staged(&frame), want, "{row}");
            }
            let tip = busy.replacen(
                working,
                &format!("{working}\n  └ Tip: Press ⌃t to open the full transcript."),
                1,
            );
            assert_eq!(codex_staged(&tip), Some(Staged::Working), "a detail row");
            let preview = busy.replacen(working, &format!("{working}\n  ↳ later"), 1);
            assert_eq!(codex_staged(&preview), None, "input waiting for the turn");
            for (row, want) in [
                ("  Worked for 1h 2m 3s • 09:41", Some(Staged::Idle)),
                ("  Worked for 12m 05s • 23:59", Some(Staged::Idle)),
                ("  Worked for 3s", None),
                ("  Worked for 3s • 21:20 PM", None),
                ("  Worked for 3s • 9:20", None),
                ("  Worked for 3x • 21:20", None),
                ("  Worked for s • 21:20", None),
                ("  Worked for 3s 2m • 21:20", None),
                ("  Worked for 1h 2m 3s 4s • 21:20", None),
                ("Worked for 3s • 21:20", None),
                ("• stub answer 1", None),
            ] {
                let frame = idle.replacen(done, row, 1);
                assert_eq!(codex_staged(&frame), want, "{row}");
            }
            let footer = "  tab to queue message";
            assert!(busy.contains(footer), "the measured hint");
            for (row, want) in [
                ("  tab to queue message and more", None),
                ("  ← for agents · ? for shortcuts", None),
                ("tab to queue message", None),
            ] {
                let frame = busy.replacen(footer, row, 1);
                assert_eq!(codex_staged(&frame), want, "{row}");
            }
            let heads = [
                "  GPT-6.3-Astra medium · /private/tmp/probe/0000000000000000000/scratchpad/p0e/…",
                "  GPT-6.3-Astra medium · /private/tmp/probe/0000000000000000000/scratchpad/p0h/",
            ];
            for (frame, head) in [(&busy, heads[0]), (&idle, heads[1])] {
                assert!(frame.contains(head), "SETUP: the measured footer head");
                for other in [
                    "  unexpected footer",
                    "  GPT-6.3-Astra · path",
                    "GPT-6.3-Astra medium · path",
                ] {
                    assert_eq!(
                        codex_staged(&frame.replacen(head, other, 1)),
                        None,
                        "{other}"
                    );
                }
                let gap = frame.replacen(head, &format!("\n{head}"), 1);
                assert_eq!(codex_staged(&gap), None, "a blank row under the rule");
            }
            let hinted = idle.trim_end().to_owned() + "\n  tab to queue message\n";
            assert_eq!(codex_staged(&hinted), None, "a hint under a finished turn");
            let shortcuts = idle.trim_end().to_owned() + "\n  ← for agents · ? for shortcuts\n";
            assert_eq!(codex_staged(&shortcuts), None, "the empty box's hint row");
            let open = busy
                .rsplitn(2, "────")
                .last()
                .unwrap_or_default()
                .to_owned();
            assert_eq!(codex_staged(&open), None, "no lower rule");
        }
    }

    /// codex 0.180.0 draws the footer's model with a space where 0.179.0 drew a
    /// hyphen: `GPT-6.2 Sol high · <path>`, was `GPT-6.2-Sol high · <path>`. The
    /// `ae refresh` probe on a real login found it (2026-12-23), and the frames
    /// here are real captures of the 0.180.0 binary against a stub provider. The
    /// model is read from the closed list alone, a drawn space standing for the
    /// hyphen of the id, so every older form reads as it always did.
    /// Provenance: tests/fixtures/codex-composer/README.md.
    mod spaced_model {
        use super::super::{
            CODEX_MODELS, HarnessIdentity, HarnessState, PersistentFooter, Release, Staged,
            classify, classify_seat, codex_footer_parts, codex_running_empty, codex_staged,
            current_identity, has_human_draft, observed_identity, parse_codex_identity, read_frame,
            read_frame_seat,
        };
        use crate::tool::ToolKind;

        /// A measured frame as `capture-pane -e` prints it.
        macro_rules! styled {
            ($name:literal) => {
                include_str!(concat!(
                    "../../tests/fixtures/codex-composer/",
                    $name,
                    ".esc"
                ))
            };
        }

        /// A measured frame as `capture-pane -p` prints it.
        macro_rules! frame {
            ($name:literal) => {
                crate::sgr::plain_text(styled!($name))
            };
        }

        /// How codex 0.180.0 draws each listed model: the catalog's display name,
        /// a space where the id has its last hyphen. `GPT-6.2 Sol` and
        /// `GPT-6.3 Astra` were measured, the others follow the same rule.
        const DRAWN: [(&str, &str); 11] = [
            ("GPT-5.6 Luna", "gpt-5.6-luna"),
            ("GPT-5.6 Sol", "gpt-5.6-sol"),
            ("GPT-5.6 Terra", "gpt-5.6-terra"),
            ("GPT-6 Astra", "gpt-6-astra"),
            ("GPT-6 Luna", "gpt-6-luna"),
            ("GPT-6 Sol", "gpt-6-sol"),
            ("GPT-6.1 Sol", "gpt-6.1-sol"),
            ("GPT-6.1 Terra", "gpt-6.1-terra"),
            ("GPT-6.2 Astra", "gpt-6.2-astra"),
            ("GPT-6.2 Sol", "gpt-6.2-sol"),
            ("GPT-6.3 Astra", "gpt-6.3-astra"),
        ];

        const RULES: [PersistentFooter; 2] = [PersistentFooter::Plain, PersistentFooter::Cell];

        fn named(model: &str, effort: Option<&str>) -> HarnessIdentity {
            HarnessIdentity {
                model: Some(model.to_owned()),
                effort: effort.map(str::to_owned),
            }
        }

        /// Every reader of the footer, on one capture.
        #[derive(Debug, PartialEq)]
        struct Readings {
            frame: Option<(HarnessState, Option<String>)>,
            seat: HarnessState,
            draft: bool,
            current: HarnessIdentity,
            observed: HarnessIdentity,
            staged: [Option<Staged>; 2],
            running_empty: [bool; 2],
        }

        fn readings(capture: &str) -> Readings {
            Readings {
                frame: read_frame(capture, ToolKind::Codex)
                    .map(|frame| (frame.state, frame.current)),
                seat: classify_seat(capture, ToolKind::Codex, &Release::Unproven),
                draft: has_human_draft(capture, ToolKind::Codex),
                current: current_identity(capture, ToolKind::Codex),
                observed: observed_identity(capture, ToolKind::Codex),
                staged: RULES.map(|rule| codex_staged(capture, rule)),
                running_empty: RULES.map(|rule| codex_running_empty(capture, rule)),
            }
        }

        /// `capture` with every listed model in it drawn with a hyphen, as
        /// codex 0.179.0 and before drew it.
        fn hyphened(capture: &str) -> String {
            DRAWN.iter().fold(capture.to_owned(), |text, (drawn, _)| {
                text.replace(
                    &format!("{drawn} "),
                    &format!("{} ", drawn.replace(' ', "-")),
                )
            })
        }

        /// `capture` with every listed model in it drawn with a space.
        fn spaced(capture: &str) -> String {
            DRAWN.iter().fold(capture.to_owned(), |text, (drawn, _)| {
                text.replace(
                    &format!("{} ", drawn.replace(' ', "-")),
                    &format!("{drawn} "),
                )
            })
        }

        /// A ruled empty box over a footer head, the pane 80 columns wide.
        fn screen(head: &str) -> String {
            let rule = "─".repeat(80);
            format!("• Done.\n\n{rule}\n› Ask Codex to do anything\n{rule}\n  {head} · ~/work\n")
        }

        /// One measured 0.180.0 frame: its footer draws the spaced model, every
        /// reader reads its state, row, model and effort, and every reader answers
        /// as it does for the same frame drawn with the hyphen of 0.179.0.
        fn reads_as_the_hyphen_footer_did(
            name: &str,
            capture: &str,
            footer: &str,
            state: HarnessState,
            current: Option<&str>,
            want: &HarnessIdentity,
        ) {
            assert!(
                capture.contains(footer),
                "{name}: the fixture draws the spaced model"
            );
            let read = read_frame(capture, ToolKind::Codex);
            assert_eq!(
                read.as_ref().map(|frame| frame.state),
                Some(state),
                "{name}"
            );
            if let Some(current) = current {
                assert_eq!(
                    read.and_then(|frame| frame.current).as_deref(),
                    Some(current),
                    "{name}: the row the verdict is judged by"
                );
            }
            assert_eq!(
                classify_seat(capture, ToolKind::Codex, &Release::Unproven),
                state,
                "{name}"
            );
            assert!(!has_human_draft(capture, ToolKind::Codex), "{name}");
            for got in [
                current_identity(capture, ToolKind::Codex),
                observed_identity(capture, ToolKind::Codex),
            ] {
                assert_eq!(&got, want, "{name}");
            }
            let twin = hyphened(capture);
            assert_ne!(twin, capture, "{name}: the twin draws the hyphen");
            assert_eq!(readings(capture), readings(&twin), "{name}");
        }

        #[test]
        fn the_measured_0_180_0_sol_frames_read_state_model_and_effort_as_the_hyphen_footer_did() {
            let sol_high = named("gpt-6.2-sol", Some("high"));
            let working = "• Working (11s • esc to interrupt)";
            let footer = "GPT-6.2 Sol high · ";
            for (name, capture, state, current) in [
                (
                    "idle 199x39",
                    frame!("codex-idle-0.180.0-199x39"),
                    HarnessState::Idle,
                    None,
                ),
                (
                    "busy 199x39",
                    frame!("codex-busy-0.180.0-199x39"),
                    HarnessState::Busy,
                    Some(working),
                ),
                (
                    "idle, the footer over two rows",
                    frame!("codex-idle-wrapped-0.180.0-80x23"),
                    HarnessState::Idle,
                    None,
                ),
                (
                    "busy, the footer over two rows",
                    frame!("codex-busy-wrapped-0.180.0-80x23"),
                    HarnessState::Busy,
                    Some(working),
                ),
                (
                    "a turn over an empty box 80x30",
                    frame!("codex-working-0.180.0-80x30"),
                    HarnessState::Busy,
                    Some("• Working (10s • esc to interrupt)"),
                ),
            ] {
                reads_as_the_hyphen_footer_did(name, &capture, footer, state, current, &sol_high);
            }
        }

        #[test]
        fn the_measured_0_180_0_astra_frames_read_state_model_and_effort_as_the_hyphen_footer_did()
        {
            let working = "• Working (11s • esc to interrupt)";
            let fast = "GPT-6.3 Astra medium fast · ";
            let mode = "GPT-6.3 Astra persistent fast · ";
            let medium = named("gpt-6.3-astra", Some("medium"));
            for (name, capture, footer, state, current, want) in [
                (
                    "idle, Fast mode, over two rows",
                    frame!("codex-idle-fast-wrapped-0.180.0-80x23"),
                    fast,
                    HarnessState::Idle,
                    None,
                    medium.clone(),
                ),
                (
                    "busy, Fast mode, over two rows",
                    frame!("codex-busy-fast-wrapped-0.180.0-80x23"),
                    fast,
                    HarnessState::Busy,
                    Some(working),
                    medium,
                ),
                (
                    "busy, Persistent and Fast mode",
                    frame!("codex-busy-persistent-fast-0.180.0-199x39"),
                    mode,
                    HarnessState::Busy,
                    Some(working),
                    // The mode word stands where an effort stands: no effort.
                    named("gpt-6.3-astra", None),
                ),
            ] {
                reads_as_the_hyphen_footer_did(name, &capture, footer, state, current, &want);
            }
        }

        #[test]
        fn every_listed_model_reads_by_its_drawn_spelling_as_the_id_the_harness_takes() {
            let mut listed = CODEX_MODELS.to_vec();
            listed.sort_unstable();
            let mut drawn: Vec<&str> = DRAWN.iter().map(|(_, id)| *id).collect();
            drawn.sort_unstable();
            assert_eq!(
                drawn, listed,
                "a listed model needs its drawn spelling here"
            );
            for (spelling, id) in DRAWN {
                for name in [
                    spelling.to_owned(),
                    spelling.to_ascii_lowercase(),
                    spelling.to_ascii_uppercase(),
                    spelling.replace(' ', "-"),
                ] {
                    for footer in [
                        format!("{name} high · ~/work · main"),
                        format!("{name} high fast · ~/work · main"),
                    ] {
                        assert_eq!(
                            parse_codex_identity(&footer),
                            named(id, Some("high")),
                            "{footer}"
                        );
                    }
                }
            }
            // A space for every hyphen reads too: the name is joined with
            // hyphens and matched whole. No capture draws it.
            assert_eq!(
                parse_codex_identity("GPT 6.2 Sol high · ~/work"),
                named("gpt-6.2-sol", Some("high"))
            );
        }

        #[test]
        fn a_spaced_footer_proves_a_frame_idle_exactly_as_the_hyphen_footer_does() {
            let sol_high = named("gpt-6.2-sol", Some("high"));
            for head in [
                "GPT-6.2 Sol high",
                "GPT-6.2 Sol high fast",
                "gpt-6.2 sol high",
                "GPT-6.2 SOL high",
                "GPT-6.2-Sol high",
            ] {
                let capture = screen(head);
                assert_eq!(
                    read_frame(&capture, ToolKind::Codex).map(|frame| frame.state),
                    Some(HarnessState::Idle),
                    "{head}"
                );
                assert_eq!(
                    current_identity(&capture, ToolKind::Codex),
                    sol_high,
                    "{head}"
                );
                assert_eq!(
                    observed_identity(&capture, ToolKind::Codex),
                    sol_high,
                    "{head}"
                );
            }
            // Where the model is read and no effort is, the frame stays unread,
            // as it does with the hyphen.
            for head in ["GPT-6.2 Sol fast", "GPT-6.2 Sol turbo", "GPT-6.2 Sol Fast"] {
                let capture = screen(head);
                assert_eq!(read_frame(&capture, ToolKind::Codex), None, "{head}");
                assert_eq!(
                    current_identity(&capture, ToolKind::Codex),
                    named("gpt-6.2-sol", None),
                    "{head}"
                );
                assert_eq!(
                    readings(&capture),
                    readings(&hyphened(&capture)),
                    "{head}: as with the hyphen"
                );
            }
        }

        #[test]
        fn a_spaced_name_that_is_not_a_whole_listed_id_leaves_the_footer_unread() {
            for head in [
                // No model of the list.
                "GPT-9 Foo high",
                "GPT-9 Foo fast",
                "GPT-9 Foo medium fast",
                // A listed id with something more or less in it.
                "GPT-6.2 Sol-x high",
                "GPT-6.2 Solar high",
                "GPT-6.2 Sol2 high",
                "GPT-6.2 So high",
                "GPT-6 2 Sol high",
                "GPT-6.2  Sol high",
                // The tier word is read from the closed list, spaced or not.
                "GPT-6.2 Sol high turbo",
                "GPT-6.2 Sol high Fast",
                "GPT-6.2 Sol high fast fast",
                "GPT-6.2 Sol medium fast turbo",
                // No effort at all.
                "GPT-6.2 Sol",
            ] {
                let capture = screen(head);
                assert_eq!(read_frame(&capture, ToolKind::Codex), None, "{head}");
                assert_eq!(
                    classify(&capture, ToolKind::Codex),
                    HarnessState::Unknown,
                    "{head}"
                );
                assert_eq!(
                    readings(&capture).current,
                    HarnessIdentity::default(),
                    "{head}"
                );
                assert_eq!(
                    readings(&capture).observed,
                    HarnessIdentity::default(),
                    "{head}"
                );
            }
            // The hyphen form of an unlisted id still proves its frame, and names
            // no model: the read of every release before 0.180.0.
            let hyphen = screen("GPT-9-Foo high");
            assert_eq!(
                read_frame(&hyphen, ToolKind::Codex).map(|frame| frame.state),
                Some(HarnessState::Idle)
            );
            assert_eq!(
                current_identity(&hyphen, ToolKind::Codex),
                HarnessIdentity {
                    model: None,
                    effort: Some("high".to_owned())
                }
            );
        }

        #[test]
        fn every_measured_hyphen_frame_reads_the_same_with_its_model_drawn_with_a_space() {
            for (name, capture) in [
                ("0.174.0 idle 80x30", frame!("codex-idle-0.174.0-80x30")),
                ("0.174.0 idle 88x30", frame!("codex-idle-0.174.0-88x30")),
                ("0.174.0 idle 52x30", frame!("codex-idle-0.174.0-52x30")),
                ("0.174.0 idle 30x30", frame!("codex-idle-0.174.0-30x30")),
                ("0.174.0 working", frame!("codex-working-0.174.0-80x30")),
                ("0.174.0 chip", frame!("codex-working-draft-0.174.0-80x30")),
                ("0.177.4 idle", frame!("codex-idle-fast-0.177.4-199x39")),
                ("0.177.4 busy", frame!("codex-busy-fast-0.177.4-199x39")),
                (
                    "0.177.4 idle, wrapped",
                    frame!("codex-idle-fast-wrapped-0.177.4-80x23"),
                ),
                (
                    "0.177.4 busy, wrapped",
                    frame!("codex-busy-fast-wrapped-0.177.4-80x23"),
                ),
                (
                    "0.177.4 compacting",
                    frame!("codex-busy-persistent-fast-0.177.4-199x39"),
                ),
                (
                    "0.177.4 staged draft",
                    frame!("codex-working-draft-framed-0.177.4-80x30"),
                ),
                (
                    "0.177.4 ended turn",
                    frame!("codex-idle-draft-framed-0.177.4-80x30"),
                ),
                (
                    "0.178.0 staged draft",
                    frame!("codex-working-draft-framed-0.178.0-80x30"),
                ),
                ("0.178.0 empty box", frame!("codex-working-0.178.0-80x30")),
                (
                    "0.178.0 persistent draft",
                    frame!("codex-working-draft-framed-persistent-fast-0.178.0-199x39"),
                ),
                (
                    "0.178.0 persistent empty box",
                    frame!("codex-working-persistent-fast-0.178.0-199x39"),
                ),
                (
                    "0.178.0 persistent ended turn",
                    frame!("codex-idle-draft-framed-persistent-0.178.0-199x39"),
                ),
                (
                    "0.178.0 sleeping",
                    frame!("codex-sleeping-persistent-0.178.0-199x39"),
                ),
            ] {
                let twin = spaced(&capture);
                assert_ne!(
                    twin, capture,
                    "{name}: it draws a listed model with a hyphen"
                );
                assert_eq!(readings(&twin), readings(&capture), "{name}");
            }
        }

        #[test]
        fn a_staged_draft_and_an_empty_box_read_under_a_spaced_footer() {
            let working = Some(Staged::Working);
            let ended = Some(Staged::Idle);
            for (name, capture, staged, running_empty) in [
                (
                    "a draft over a running turn",
                    frame!("codex-working-draft-framed-0.180.0-80x30"),
                    [working, working],
                    [false, false],
                ),
                (
                    "a draft after the turn ended",
                    frame!("codex-idle-draft-framed-0.180.0-80x30"),
                    [ended, ended],
                    [false, false],
                ),
                (
                    "a running turn over an empty box",
                    frame!("codex-working-0.180.0-80x30"),
                    [None, None],
                    [true, true],
                ),
                (
                    "a Persistent draft, the cell on the last row",
                    frame!("codex-working-draft-framed-persistent-fast-0.180.0-199x39"),
                    [None, working],
                    [false, false],
                ),
                (
                    "a Persistent turn over an empty box",
                    frame!("codex-busy-persistent-fast-0.180.0-199x39"),
                    [None, None],
                    [false, true],
                ),
                (
                    "a Persistent draft after the turn ended",
                    frame!("codex-idle-draft-framed-persistent-fast-0.180.0-199x39"),
                    [None, ended],
                    [false, false],
                ),
            ] {
                assert_eq!(
                    RULES.map(|rule| codex_staged(&capture, rule)),
                    staged,
                    "{name}"
                );
                assert_eq!(
                    RULES.map(|rule| codex_running_empty(&capture, rule)),
                    running_empty,
                    "{name}"
                );
            }
            // The cell stands for a running turn only where the footer names the
            // mode, which the spaced footer must give.
            let draft = frame!("codex-working-draft-framed-persistent-fast-0.180.0-199x39");
            let medium = draft.replacen("persistent fast", "medium fast", 1);
            assert_ne!(medium, draft, "SETUP: the mode in the head");
            assert_eq!(codex_staged(&medium, PersistentFooter::Cell), None);
        }

        /// `capture` with its last row replaced by `row`.
        fn with_last_row(capture: &str, row: &str) -> String {
            let body = capture.trim_end_matches('\n');
            let (head, _) = body.rsplit_once('\n').expect("a last row");
            format!("{head}\n{row}\n")
        }

        /// The running Persistent cell as codex 0.180.0 draws it on the draft row
        /// is `Persistent (11s)`; the glyph of 0.179.0 and 0.178.0 reads too. The
        /// SYNTHETIC rows change the cell of the measured frame.
        #[test]
        fn only_a_measured_running_persistent_cell_stands_for_a_staged_draft() {
            let draft = frame!("codex-working-draft-framed-persistent-fast-0.180.0-199x39");
            let measured = draft.trim_end().lines().last().expect("a last row");
            assert_eq!(
                measured.trim(),
                "Persistent (11s)",
                "SETUP: the measured cell"
            );
            for (cell, reads) in [
                ("Persistent (11s)", true),
                ("Persistent (59s)", true),
                ("Persistent (1m 05s)", true),
                ("Persistent (1h 02m 05s)", true),
                ("∞ Persistent (11s)", true),
                ("∞ Sleeping", true),
                ("Persistent", false),
                ("Persistent ()", false),
                ("Persistent (soon)", false),
                ("Persistent (11s", false),
                ("Persistent 11s", false),
                ("persistent (11s)", false),
                ("x Persistent (11s)", false),
                ("∞∞ Persistent (11s)", false),
                ("∞  Persistent (11s)", false),
                ("| Persistent (11s)", false),
                ("Persistent (11s) x", false),
                ("Persistent (11s) | ⚠ 2 warnings · f2 to view", false),
                ("Persistent (11s) · ⚠ 2 warnings · f2 to view", false),
                ("Sleeping", false),
                ("Pursuing goal (11s)", false),
            ] {
                let row = with_last_row(&draft, &format!("{cell:>199}"));
                assert_eq!(
                    codex_staged(&row, PersistentFooter::Cell),
                    reads.then_some(Staged::Working),
                    "{cell}"
                );
                assert_eq!(codex_staged(&row, PersistentFooter::Plain), None, "{cell}");
            }
        }

        /// The labels of a running Persistent turn's last row over an empty box,
        /// as 0.180.0 (pipes) and 0.178.0 (middots) draw them, and the warnings.
        const PIPE: &str = "← for agents | ? for shortcuts";
        const DOT: &str = "← for agents · ? for shortcuts";
        const WARN: &str = "⚠ 2 warnings · f2 to view";

        /// Whether a codex that draws its footer with the cell reads `labels` and
        /// `cells` (`{w}` is the warnings cell) as a running turn over an empty
        /// box, in the last row of the measured 0.180.0 frame.
        fn running_row_reads(labels: &str, cells: &str) -> bool {
            let empty = frame!("codex-busy-persistent-fast-0.180.0-199x39");
            let row = format!("  {labels}    {}", cells.replace("{w}", WARN));
            let row = with_last_row(&empty, &row);
            assert!(
                !codex_running_empty(&row, PersistentFooter::Plain),
                "{cells}"
            );
            codex_running_empty(&row, PersistentFooter::Cell)
        }

        /// The last row of a running Persistent turn over an empty box comes in
        /// two measured styles: 0.180.0 draws pipes and no glyph
        /// (`codex-busy-persistent-fast-0.180.0-199x39`), 0.178.0 middots and the
        /// glyph (`codex-working-persistent-fast-0.178.0-199x39`). The SYNTHETIC
        /// rows rebuild the measured row from its parts.
        #[test]
        fn the_running_row_over_an_empty_box_reads_in_the_two_measured_styles() {
            let empty = frame!("codex-busy-persistent-fast-0.180.0-199x39");
            let measured = empty.trim_end().lines().last().expect("a last row");
            assert_eq!(
                measured.split_whitespace().collect::<Vec<_>>().join(" "),
                format!("{PIPE} Persistent (11s) | {WARN}"),
                "SETUP: the measured row"
            );
            for (why, labels, cells) in [
                ("0.180.0", PIPE, "Persistent (11s) | {w}"),
                (
                    "0.180.0, one warning",
                    PIPE,
                    "Persistent (11s) | ⚠ 1 warning · f2 to view",
                ),
                ("0.180.0, no warning", PIPE, "Persistent (11s)"),
                ("0.180.0, an hour", PIPE, "Persistent (1h 02m 05s) | {w}"),
                ("0.178.0", DOT, "∞ Persistent (11s) · {w}"),
                ("0.178.0, no warning", DOT, "∞ Persistent (11s)"),
                ("0.178.0, asleep", DOT, "∞ Sleeping · {w}"),
            ] {
                assert!(running_row_reads(labels, cells), "{why}");
            }
        }

        /// A mix of the two styles, another lead, a timer that is missing or does
        /// not parse, and another cell stay unread.
        #[test]
        fn a_running_row_in_no_measured_style_stays_unread() {
            for (why, labels, cells) in [
                ("pipes with the glyph", PIPE, "∞ Persistent (11s) | {w}"),
                (
                    "pipe labels, middot warnings",
                    PIPE,
                    "Persistent (11s) · {w}",
                ),
                (
                    "pipe labels, glyph, middot",
                    PIPE,
                    "∞ Persistent (11s) · {w}",
                ),
                (
                    "middot labels, pipe warnings",
                    DOT,
                    "∞ Persistent (11s) | {w}",
                ),
                ("middot labels, no glyph", DOT, "Persistent (11s) · {w}"),
                (
                    "middot labels, no glyph, pipe",
                    DOT,
                    "Persistent (11s) | {w}",
                ),
                (
                    "middot labels, no glyph, no warning",
                    DOT,
                    "Persistent (11s)",
                ),
                ("no cell", PIPE, "{w}"),
                ("no cell, a pipe", PIPE, "| {w}"),
                ("a cell with no timer", PIPE, "Persistent | {w}"),
                ("a timer that is no time", PIPE, "Persistent (soon) | {w}"),
                ("an empty timer", PIPE, "Persistent () | {w}"),
                ("an open timer", PIPE, "Persistent (11s | {w}"),
                ("another lead", PIPE, "x Persistent (11s) | {w}"),
                ("another glyph", PIPE, "∞∞ Persistent (11s) | {w}"),
                ("a pipe and no warning", PIPE, "Persistent (11s) |"),
                (
                    "a pipe and an unknown warning",
                    PIPE,
                    "Persistent (11s) | ⚠ 2 gremlins",
                ),
                (
                    "a pipe and a clipped warning",
                    PIPE,
                    "Persistent (11s) | ⚠ 2 warnings",
                ),
                (
                    "another cell first",
                    PIPE,
                    "Plan mode | Persistent (11s) | {w}",
                ),
                ("another cell", PIPE, "Plan mode | {w}"),
                (
                    "a double space in the labels",
                    "← for agents  | ? for shortcuts",
                    "Persistent (11s) | {w}",
                ),
                (
                    "the first label alone",
                    "← for agents |",
                    "Persistent (11s) | {w}",
                ),
                (
                    "the second label alone",
                    "? for shortcuts",
                    "Persistent (11s) | {w}",
                ),
                (
                    "a third label",
                    "← for agents | ? for shortcuts | x",
                    "Persistent (11s) | {w}",
                ),
            ] {
                assert!(!running_row_reads(labels, cells), "{why}: {cells}");
            }
        }

        /// A plain-text frame of an older release, from
        /// tests/fixtures/harness-state/.
        macro_rules! legacy {
            ($name:literal) => {
                include_str!(concat!(
                    "../../tests/fixtures/harness-state/",
                    $name,
                    ".txt"
                ))
            };
        }

        /// What a seat whose start proved codex 0.180.0 reads of `capture`:
        /// the frame, where the blank-row composer at rest reads Idle.
        fn proven(capture: &str) -> Option<(HarnessState, Option<String>)> {
            let release = Release::Current("0.180.0".to_owned());
            read_frame_seat(capture, ToolKind::Codex, &release)
                .map(|frame| (frame.state, frame.current))
        }

        /// SYNTHETIC twins: each frame below was measured with a hyphen by an
        /// older release, and its model is redrawn with a space. The blank-row
        /// and hinted frames read through `codex_hinted_cut` and the proven
        /// release, not through the ruled box of the 0.180.0 captures.
        #[test]
        fn the_measured_blank_row_frames_read_the_same_with_a_spaced_model() {
            let sol_high = named("gpt-6.2-sol", Some("high"));
            let busy = |hint: &str| Some((HarnessState::Busy, Some(hint.to_owned())));
            let idle = || Some((HarnessState::Idle, None));
            let agents = "← for agents · esc to interrupt";
            for (name, capture, unproven, release) in [
                (
                    "0.174.0 stream, 80 wide",
                    legacy!("codex-stream-blank-0.174.0-80w"),
                    busy(agents),
                    busy(agents),
                ),
                (
                    "0.174.0 stream, 28 wide",
                    legacy!("codex-stream-blank-0.174.0-28w"),
                    busy("esc to interrupt"),
                    busy("esc to interrupt"),
                ),
                (
                    "0.174.0 stream under the ruled box, 80 wide",
                    legacy!("codex-stream-ruled-0.174.0-80w"),
                    busy(agents),
                    busy(agents),
                ),
                (
                    "0.174.0 stream under the ruled box, 28 wide",
                    legacy!("codex-stream-ruled-0.174.0-28w"),
                    busy("esc to interrupt"),
                    busy("esc to interrupt"),
                ),
                (
                    "0.174.0 composer at rest",
                    legacy!("codex-idle-blank-0.174.0-80w"),
                    None,
                    idle(),
                ),
                (
                    "0.174.0 composer at rest, warning cell",
                    legacy!("codex-idle-blank-warning-0.174.0-80w"),
                    None,
                    idle(),
                ),
            ] {
                let twin = spaced(capture);
                assert_ne!(
                    twin, capture,
                    "{name}: it draws a listed model with a hyphen"
                );
                assert_eq!(readings(&twin).frame, unproven, "{name}: unproven");
                assert_eq!(proven(&twin), release, "{name}: a seat proven at 0.180.0");
                if unproven.is_some() {
                    assert_eq!(readings(&twin).current, sol_high, "{name}");
                }
            }
        }

        /// SYNTHETIC twins of the other measured frames of those layouts.
        #[test]
        fn every_other_measured_hinted_frame_reads_the_same_with_a_spaced_model() {
            for (name, capture) in [
                ("0.173.0 stream", legacy!("codex-stream-blank-0.173.0-80w")),
                (
                    "0.173.0 padded, at rest",
                    legacy!("codex-idle-blank-padded-0.173.0-100w"),
                ),
                (
                    "0.174.0 at rest, 28 wide",
                    legacy!("codex-idle-blank-0.174.0-28w"),
                ),
                (
                    "0.174.0 working",
                    legacy!("codex-working-blank-0.174.0-80w"),
                ),
                (
                    "0.174.0 reasoning heading",
                    legacy!("codex-reasoning-blank-0.174.0-80w"),
                ),
                ("0.174.0 queued", legacy!("codex-queued-blank-0.174.0-80w")),
                (
                    "0.174.0 steer pending",
                    legacy!("codex-steer-pending-blank-0.174.0-80w"),
                ),
                (
                    "0.174.0 startup",
                    legacy!("codex-startup-mcp-blank-0.174.0-80w"),
                ),
                ("0.159.2 idle", legacy!("codex-idle-hint-0.159.2")),
                (
                    "0.159.2 working",
                    legacy!("codex-working-hint-0.159.2-215w"),
                ),
                ("0.172 idle, 80 wide", super::WRAPPED_IDLE_WIDE),
                ("0.172 idle, 44 wide", super::WRAPPED_IDLE_NARROW),
                ("0.172 working", super::WRAPPED_WORKING),
                ("0.172 waiting", super::WRAPPED_WAITING),
            ] {
                let twin = spaced(capture);
                assert_ne!(
                    twin, capture,
                    "{name}: it draws a listed model with a hyphen"
                );
                assert_eq!(
                    (readings(&twin), proven(&twin)),
                    (readings(capture), proven(capture)),
                    "{name}"
                );
            }
        }

        /// The 0.172 wrapped captures name their model and prove no state; so do
        /// their spaced twins.
        #[test]
        fn the_wrapped_0_172_frames_with_a_spaced_model_name_it_and_prove_no_state() {
            let sol_high = named("gpt-6.2-sol", Some("high"));
            for (name, capture) in [
                ("idle, 80 wide", super::WRAPPED_IDLE_WIDE),
                ("idle, 44 wide", super::WRAPPED_IDLE_NARROW),
                ("working", super::WRAPPED_WORKING),
                ("waiting", super::WRAPPED_WAITING),
            ] {
                let twin = spaced(capture);
                assert_eq!(classify(&twin, ToolKind::Codex), HarnessState::Unknown);
                assert!(!has_human_draft(&twin, ToolKind::Codex), "{name}");
                let read = readings(&twin);
                assert_eq!(
                    (&read.current, &read.observed),
                    (&sol_high, &sol_high),
                    "{name}"
                );
            }
        }

        /// A second footer-shaped row, above the composer or where the wrapped
        /// footer continues, cuts nothing: it is the same rule for a spaced name
        /// as for a hyphenated one.
        #[test]
        fn a_second_spaced_footer_or_a_broken_spaced_name_leaves_the_hinted_frame_unread() {
            let wrap = spaced(super::WRAPPED_IDLE_WIDE);
            assert_ne!(wrap, super::WRAPPED_IDLE_WIDE, "SETUP: the model is spaced");
            let sol_high = named("gpt-6.2-sol", Some("high"));
            assert_eq!(
                current_identity(&wrap, ToolKind::Codex),
                sol_high,
                "control"
            );
            assert_eq!(
                observed_identity(&wrap, ToolKind::Codex),
                sol_high,
                "control"
            );
            for (why, capture) in [
                (
                    "another footer in the transcript",
                    format!("  GPT-6 Sol high · ~/other\n\n{wrap}"),
                ),
                (
                    "another footer where a continuation belongs",
                    wrap.replace("  0% left", "  GPT-6 Sol high · ~/other"),
                ),
                (
                    "a break inside the model",
                    wrap.replace("GPT-6.2 Sol", "GPT-6.2\n  Sol"),
                ),
                (
                    "a break inside the effort",
                    wrap.replace("Sol high", "Sol hi\n  gh"),
                ),
                (
                    "a continuation with no indent",
                    wrap.replace("  0% left", "0% left"),
                ),
            ] {
                assert_ne!(capture, wrap, "{why}: SETUP");
                for identity in [
                    current_identity(&capture, ToolKind::Codex),
                    observed_identity(&capture, ToolKind::Codex),
                ] {
                    assert_eq!(identity, HarnessIdentity::default(), "{why}: {capture}");
                }
            }
            // A second row that names no listed model is no footer, so it cuts
            // nothing. The hyphen form of an unlisted id is a footer by its prefix.
            let unlisted = format!("  GPT-9 Foo high · ~/other\n\n{wrap}");
            assert_eq!(observed_identity(&unlisted, ToolKind::Codex), sol_high);
        }

        /// A name one character off a listed id, or glued to the word after it,
        /// is no listed id.
        #[test]
        fn a_spaced_name_one_character_off_a_listed_id_or_glued_to_its_effort_is_unread() {
            for head in [
                "GPT-9 Sol high",
                "GPT-7 Sol high",
                "GPT-6.2 Sul high",
                "GPT-6.2 Sob high",
                "GPT-6.3 Astro high",
                "GPT-6.3 Astra-x high",
                "GPT-6.2 Solhigh",
                "GPT-6.2 Sol,high",
            ] {
                let capture = screen(head);
                assert_eq!(read_frame(&capture, ToolKind::Codex), None, "{head}");
                for identity in [
                    current_identity(&capture, ToolKind::Codex),
                    observed_identity(&capture, ToolKind::Codex),
                ] {
                    assert_eq!(identity, HarnessIdentity::default(), "{head}");
                }
            }
        }

        /// The split of a footer row, byte for byte: the model as the closed
        /// list spells it for a spaced name and as drawn for a one-word name,
        /// the effort, and everything after the first ` · ` as the path.
        #[test]
        fn the_footer_split_keeps_the_model_effort_and_path_bytes_of_either_spelling() {
            for (line, want) in [
                (
                    "  GPT-6.2 Sol high · ~/work · main",
                    Some(("gpt-6.2-sol", "high", "~/work · main")),
                ),
                (
                    "GPT-6.3 Astra medium fast · /a b/c · x",
                    Some(("gpt-6.3-astra", "medium", "/a b/c · x")),
                ),
                ("gpt-6.2 sol high · ~", Some(("gpt-6.2-sol", "high", "~"))),
                (
                    "GPT-6.2 SOL persistent fast · ~/w",
                    Some(("gpt-6.2-sol", "persistent", "~/w")),
                ),
                (
                    "  GPT-6.2-Sol high · ~/work · main",
                    Some(("GPT-6.2-Sol", "high", "~/work · main")),
                ),
                (
                    "GPT-9-Foo medium fast · p",
                    Some(("GPT-9-Foo", "medium", "p")),
                ),
                // The effort slot holds the word after the name, as for a hyphen.
                ("GPT-6.2 Sol fast · p", Some(("gpt-6.2-sol", "fast", "p"))),
                ("GPT-6.2-Sol fast · p", Some(("GPT-6.2-Sol", "fast", "p"))),
                // A name that is no listed id keeps the one-word split.
                ("GPT-9 Foo fast · p", Some(("GPT-9", "Foo", "p"))),
                ("GPT-6.2 Sol · p", Some(("GPT-6.2", "Sol", "p"))),
                ("GPT-6.2 Solhigh · p", Some(("GPT-6.2", "Solhigh", "p"))),
                // No path.
                ("GPT-6.2 Sol high · ", None),
                ("GPT-6.2 Sol high fast · ", None),
                ("GPT-6.2-Sol high · ", None),
                ("GPT-6.2 Sol high ·", None),
                ("GPT-6.2 Sol high", None),
                // A tier word outside the list, or a second one.
                ("GPT-6.2 Sol high turbo · p", None),
                ("GPT-6.2 Sol high Fast · p", None),
                ("GPT-6.2 Sol high fast fast · p", None),
                ("GPT-6.2-Sol high turbo · p", None),
                // The name is not the whole of a listed id, or is not one word.
                ("GPT-6.2 Sol-x high · p", None),
                ("GPT-6.2 Solar high · p", None),
                ("GPT-6.2  Sol high · p", None),
                ("GPT-9 Foo high · p", None),
                // No effort at all.
                ("GPT-6.2 · p", None),
                ("· p", None),
            ] {
                assert_eq!(codex_footer_parts(line), want, "{line:?}");
            }
        }
    }

    mod frozen_grammar_tests {
        use super::super::{FROZEN_MAX_BYTES, FrozenWitness, decode_frozen, encode_frozen};

        const DIGEST: &str = "00000000000000ff";

        fn raw(pane: &str, start: &str, digest: &str, observed: &str) -> String {
            format!("frozen1 {pane} {start} {digest} {observed}")
        }

        fn start(slot: &str, launch: &str, pid: &str) -> String {
            format!("{slot}:{launch}:{pid}")
        }

        fn accepts(text: &str) -> bool {
            decode_frozen(text).is_some()
        }

        /// The widest legal witness is 7 + 4 + 10 + 204 + 16 + 12 = 253 bytes, so
        /// the 256-byte cap only rejects early what the grammar rejects anyway.
        #[test]
        fn frozen_grammar_the_widest_witness_is_legal_and_round_trips() {
            let slot = "s".repeat(64);
            let launch = "l".repeat(128);
            let text = raw(
                "%999999999",
                &start(&slot, &launch, "4294967295"),
                "ffffffffffffffff",
                "999999999999",
            );
            assert_eq!(text.len(), 253);
            assert!(text.len() < FROZEN_MAX_BYTES);
            let expected = FrozenWitness {
                pane: "%999999999".to_owned(),
                start: start(&slot, &launch, "4294967295"),
                digest: u64::MAX,
                observed: 999_999_999_999,
            };
            assert_eq!(decode_frozen(&text), Some(expected.clone()));
            assert_eq!(encode_frozen(&expected), Some(text));
        }

        #[test]
        fn frozen_grammar_field_bounds_are_exact() {
            let ok = start("main", "abc-1", "4242");
            assert!(accepts(&raw("%0", &ok, DIGEST, "0")));
            assert!(accepts(&raw("%123456789", &ok, DIGEST, "1700000000")));
            for pane in ["%1234567890", "%", "%01", "7", "%-1", "%1a"] {
                assert!(!accepts(&raw(pane, &ok, DIGEST, "1700000000")), "{pane}");
            }
            assert!(accepts(&raw(
                "%1",
                &start(&"s".repeat(64), "l", "1"),
                DIGEST,
                "1"
            )));
            assert!(!accepts(&raw(
                "%1",
                &start(&"s".repeat(65), "l", "1"),
                DIGEST,
                "1"
            )));
            assert!(accepts(&raw(
                "%1",
                &start("s", &"l".repeat(128), "1"),
                DIGEST,
                "1"
            )));
            assert!(!accepts(&raw(
                "%1",
                &start("s", &"l".repeat(129), "1"),
                DIGEST,
                "1"
            )));
            for pid in ["4294967295", "1"] {
                assert!(
                    accepts(&raw("%1", &start("s", "l", pid), DIGEST, "1")),
                    "{pid}"
                );
            }
            for pid in ["4294967296", "0", "01", "", "-1", "+1"] {
                assert!(
                    !accepts(&raw("%1", &start("s", "l", pid), DIGEST, "1")),
                    "{pid}"
                );
            }
            assert!(accepts(&raw("%1", &ok, DIGEST, "999999999999")));
            for observed in ["1000000000000", "00", "01", "", "-1", "1e9"] {
                assert!(!accepts(&raw("%1", &ok, DIGEST, observed)), "{observed}");
            }
            for digest in [
                "00000000000000FF",
                "00000000000000f",
                "000000000000000ff",
                "00000000000000fg",
            ] {
                assert!(!accepts(&raw("%1", &ok, digest, "1")), "{digest}");
            }
        }

        #[test]
        fn frozen_grammar_refuses_noncanonical_spacing_and_characters() {
            let good = raw("%1", &start("main", "abc-1", "4242"), DIGEST, "1700000000");
            assert!(accepts(&good));
            let refused = [
                format!(" {good}"),
                format!("{good} "),
                format!("{good}\n"),
                good.replacen(' ', "  ", 1),
                good.replacen(' ', "\t", 1),
                good.replacen("frozen1", "frozen2", 1),
                good.replacen("main", "ma/in", 1),
                good.replacen("main", "mäin", 1),
                good.replacen("main:", "main:x:", 1),
                good.replacen("main:", "", 1),
                good.replacen(" 1700000000", "", 1),
                format!("{good} 1"),
                format!("{good}{}", "9".repeat(300)),
            ];
            for text in refused {
                assert!(!accepts(&text), "{text:?}");
            }
        }

        #[test]
        fn frozen_grammar_encode_writes_only_what_decode_reads_back() {
            let witness = FrozenWitness {
                pane: "%7".to_owned(),
                start: "main:abc-1:4242".to_owned(),
                digest: 255,
                observed: 1_700_000_000,
            };
            assert_eq!(
                encode_frozen(&witness).as_deref(),
                Some("frozen1 %7 main:abc-1:4242 00000000000000ff 1700000000")
            );
            for bad in [
                FrozenWitness {
                    pane: "%x".to_owned(),
                    ..witness.clone()
                },
                FrozenWitness {
                    start: "main:abc 1:4242".to_owned(),
                    ..witness.clone()
                },
                FrozenWitness {
                    observed: -1,
                    ..witness.clone()
                },
                FrozenWitness {
                    observed: 1_000_000_000_000,
                    ..witness.clone()
                },
            ] {
                assert_eq!(encode_frozen(&bad), None, "{bad:?}");
            }
        }
    }

    /// A real frame: one finished turn and a background terminal that still runs.
    const TERMINAL: &str = include_str!(
        "../../tests/fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"
    );
    /// The limit cell of Codex 0.156.1, wrapped here for 80 columns.
    const LIMIT: [&str; 2] = [
        "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to",
        "purchase more credits or try again at Sep 26th, 2026 10:11 AM.",
    ];

    /// [`TERMINAL`] with `block` as the last rows of its transcript, one blank row
    /// over the row of the background terminal.
    fn frame(block: &[&str]) -> String {
        let plain = plain_text(TERMINAL);
        let mut rows: Vec<&str> = plain.lines().collect();
        let terminal = rows
            .iter()
            .position(|row| row.contains("1 background terminal running"))
            .expect("SETUP: the row of the background terminal");
        let first = terminal - 1 - block.len();
        assert!(
            rows[first..terminal]
                .iter()
                .all(|row| row.trim().is_empty()),
            "SETUP: only blank rows are replaced: {plain}"
        );
        rows[first..terminal - 1].copy_from_slice(block);
        let frame = rows.join("\n");
        assert_eq!(
            background_work(&frame, ToolKind::Codex).as_deref(),
            Some("1 background terminal running"),
            "SETUP: the terminal runs: {frame}"
        );
        assert!(
            limit_rows(&frame, "codex").is_some(),
            "SETUP: a limit is in view: {frame}"
        );
        frame
    }

    #[test]
    fn a_codex_limit_that_stands_wins_over_a_background_terminal() {
        let frame = frame(&LIMIT);
        assert!(standing_limit(&frame, "codex"), "{frame}");
    }

    #[test]
    fn an_old_codex_limit_row_does_not_hide_a_background_terminal() {
        let [head, tail] = LIMIT;
        let frame = frame(&[
            head,
            tail,
            "",
            "› RUNBG1",
            "",
            "• Synthetic reply from the local stub.",
        ]);
        assert!(!standing_limit(&frame, "codex"), "{frame}");
    }
}
