//! Tracked requests — the `ask` and `review` helpers.
//!
//! Both verbs require a nonblank body and a sender from `AE_SENDER_OVERRIDE`
//! or the pane's own stamp. An external sink (`telegram:*`,
//! `discord:*`, `ae:compact:*`, `ae:reboot:*`, `ae:seats:*`) is event-only;
//! any other target is resolved —
//! `%pane` passthrough, `@session:agent` across sessions when explicitly
//! authorized, exact `alias:name`, else a unique alias, else a unique bare name;
//! a request id is minted (`<prefix>-<YYYYMMDDTHHMMSSZ>-<8 hex>`); the message
//! is composed with the header, the optional review instructions and the
//! one-line reply footer whose command names the resolved target, the id and
//! the reply label.
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::deliver::Stage;
use crate::inventory::ServerId;
use crate::json::Value;
use crate::meta;
use crate::requests::is_slot;
use crate::state::{self, EXIT_FAILED, EXIT_USAGE};
use crate::store;
use crate::time::Timestamp;
use crate::tmux::ObservedAgent;
use crate::transport;

/// The two tracked-request helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `ask`.
    Ask,
    /// `review`.
    Review,
}

/// The `ask` usage text.
pub const ASK_USAGE: &str = "Usage: ask [--cross-session] <agent-name|pane-id|@session:agent> <question>\n  Like send, but embeds your identity and reply command in the message.\n";

/// The `review` usage text.
pub const REVIEW_USAGE: &str = "Usage: review [--cross-session] <agent-name|pane-id|@session:agent> <request>\n  Ask another agent for a critical review and require a reply via send.\n";

/// The explicit capability flag for a delivery outside the helper's session.
pub const CROSS_SESSION_FLAG: &str = "--cross-session";

/// The placeholder in a spawn brief's reply command: the `assign` it opened is
/// answered like a question.
pub const ASSIGN_REPLY_LABEL: &str = "<your reply>";

/// The review instructions — its continuation lines carry four spaces of
/// indentation.
pub const REVIEW_INSTRUCTIONS: &str = "Review instructions:\n    - Focus on correctness, regressions, edge cases, missing tests, and callers/docs needing updates.\n    - Findings first. Keep summaries brief.\n    - Use severity labels: BLOCKER, IMPORTANT, NIT.\n    - If no issues are found, say \"No findings\" explicitly.";

impl Kind {
    /// The event action.
    #[must_use]
    pub const fn action(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Review => "review",
        }
    }

    /// The request id prefix — `ae` for a question, `review` for a review.
    #[must_use]
    pub const fn id_prefix(self) -> &'static str {
        match self {
            Self::Ask => "ae",
            Self::Review => "review",
        }
    }

    /// The message header.
    #[must_use]
    pub const fn header(self) -> &'static str {
        match self {
            Self::Ask => "REQUEST",
            Self::Review => "REVIEW REQUEST",
        }
    }

    /// The instructions block a review carries and a question does not.
    #[must_use]
    pub const fn instructions(self) -> Option<&'static str> {
        match self {
            Self::Ask => None,
            Self::Review => Some(REVIEW_INSTRUCTIONS),
        }
    }

    /// The placeholder in the reply command.
    #[must_use]
    pub const fn reply_label(self) -> &'static str {
        match self {
            Self::Ask => "<your reply>",
            Self::Review => "<your review>",
        }
    }

    /// The usage text.
    #[must_use]
    pub const fn usage(self) -> &'static str {
        match self {
            Self::Ask => ASK_USAGE,
            Self::Review => REVIEW_USAGE,
        }
    }
}

/// A parsed argv: the target as typed, the body as `"$*"` joins it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Whether the caller passed `--cross-session` before the target.
    pub cross_session: bool,
    /// The target name, pane id or `@session:agent`.
    pub target: String,
    /// The remaining words joined by one space.
    pub body: String,
}

/// Fewer than two words after the meta directory: the usage text, exit
/// [`EXIT_USAGE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage;

/// Parse the argv after the meta directory: `<target> <word…>`.
///
/// # Errors
///
/// [`Usage`] for fewer than two words.
pub fn parse(tail: &[String]) -> Result<Parsed, Usage> {
    let (cross_session, tail) = split_cross_session_flag(tail);
    match tail {
        [target, words @ ..] if !words.is_empty() => Ok(Parsed {
            cross_session,
            target: target.clone(),
            body: words.join(" "),
        }),
        _ => Err(Usage),
    }
}

/// Remove the one supported leading delivery capability flag.
#[must_use]
pub fn split_cross_session_flag(tail: &[String]) -> (bool, &[String]) {
    match tail.split_first() {
        Some((flag, rest)) if flag == CROSS_SESSION_FLAG => (true, rest),
        _ => (false, tail),
    }
}

/// `ae_require_body`'s test: nothing but `[[:space:]]` — space, tab, newline,
/// vertical tab, form feed, carriage return.
#[must_use]
pub fn is_blank(body: &str) -> bool {
    body.chars()
        .all(|c| c.is_ascii_whitespace() || c == '\u{b}')
}

/// The refusal for a blank body — two lines, stderr, exit
/// [`EXIT_FAILED`], nothing sent.
#[must_use]
pub fn refusal(action: &str) -> String {
    format!(
        "ae: {action} REFUSED — the message body is empty (or only whitespace). Nothing was sent.\nae: a delivered header with no body reads as a message that was received and said nothing.\n"
    )
}

/// Whether `target` is an event-only sink that is never resolved:
/// `telegram:*`, `discord:*`, exactly [`CONSOLE_SINK`], or exactly one of
/// the three permanent `ae:` ledger namespaces — `ae:compact:` (legacy-only,
/// never written again), `ae:reboot:` (the destructive writer) and
/// `ae:seats:` (reserved) — a whitelist, because the failure this family can
/// produce is a silent no-op delivery, so an `ae:`-shaped typo must still fail
/// loudly.
#[must_use]
pub fn is_external(target: &str) -> bool {
    target.starts_with("telegram:")
        || target.starts_with("discord:")
        || target == CONSOLE_SINK
        || target.starts_with("ae:compact:")
        || target.starts_with("ae:reboot:")
        || target.starts_with("ae:seats:")
}

/// Whether `target` is a sink where the HUMAN reads an AI answer: every
/// [`is_external`] sink except ae's own `ae:` ledger namespaces. A `reply`
/// to one of these is the sidebar's ordering key; a reply to `ae:compact:`,
/// `ae:reboot:` or `ae:seats:` is ledger automation, never an answer.
#[must_use]
pub fn is_human_sink(target: &str) -> bool {
    is_external(target) && !target.starts_with("ae:")
}

/// The actor the human's console asks as, and the ONE sink a `reply` to such
/// an ask names. Only the console's own submit builds it: no helper speaks as
/// it and nothing but a `reply` is addressed to it.
pub const CONSOLE_SINK: &str = "console:local";

/// First body line for an ask that carries someone else's words.
pub(crate) const FORWARDED: &str = "Forwarded or sent through a bot, not the owner's own words:";

/// The label an `ae web` owner line records on its opening as `origin`. It is
/// never an actor: the opening's actor stays [`CONSOLE_SINK`], no authority
/// check reads the label, and only `requests --verify` prints it.
pub const WEB_ORIGIN: &str = "web:local";

/// How the console sink reads wherever an AGENT sees it: the first-line marker,
/// the `REQUEST` line, the `requests` table. Stored records keep [`CONSOLE_SINK`]
/// byte for byte; only rendering maps through [`display_sender`].
pub const CONSOLE_DISPLAY: &str = "human:chat";

/// The ONE wording telling an agent how to shape a reply the human reads in
/// ae chat: the chat-asker footer in [`compose`] and the seats' context in
/// `render::console_turns` both read this, so the guidance cannot drift. One
/// plain-ASCII line, no quotes or apostrophes a shell could read.
pub const CHAT_REPLY_STYLE: &str = "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, about 15 lines unless asked for more. Markdown is allowed: bold for the few things that matter, italic, inline code, code blocks, numbered and bullet lists, http or https links and headings up to level 3; no tables, images or HTML. The reply must stand alone, as a phone shows text only. Put a substantial report in ONE local self-contained file; add its absolute path, no spaces, after the answer.";

/// Every chat style line a stored ask may end in, the current one first.
/// [`uncompose_ask`] accepts each on read; only the first is ever written.
const ACCEPTED_CHAT_REPLY_STYLES: [&str; 3] = [
    CHAT_REPLY_STYLE,
    "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more. The reply must stand alone, as a phone shows text only. Put a substantial report in ONE local self-contained file; add its absolute path, no spaces, after the answer.",
    "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more.",
];

/// The ONE stored-identity-to-display mapping. Exactly [`CONSOLE_SINK`] reads as
/// [`CONSOLE_DISPLAY`]; every other sender, `console:localx` included, passes
/// through byte for byte. Callers render with this and persist the stored form.
#[must_use]
pub fn display_sender(stored: &str) -> &str {
    if stored == CONSOLE_SINK {
        CONSOLE_DISPLAY
    } else {
        stored
    }
}

/// How a dispatcher's relayed opening reads wherever an agent or the human
/// sees its sender: the first-line marker, the `REQUEST` line, the `requests`
/// table, a chat row. Stored records keep [`CONSOLE_SINK`] and the relay keys.
pub const ORCHESTRATOR_DISPLAY: &str = "ae/orchestrator";

/// The namespace no `AE_SENDER_OVERRIDE` may name: [`ORCHESTRATOR_DISPLAY`]
/// belongs to ae's own relay frame alone. Agent names cannot contain a slash,
/// so no real seat collides.
pub(crate) const ORCHESTRATOR_NAMESPACE: &str = "ae/";

/// [`display_sender`] for an opening that may be a relay: a console ask whose
/// record carries both a `relay_origin` and a `relay_mode`, each non-empty,
/// reads as [`ORCHESTRATOR_DISPLAY`], whatever mode word a later core wrote.
/// An older relay (an origin and no mode) and a mode with no origin keep the
/// ordinary mapping, so a record can never claim the dispatcher's name without
/// naming the dispatcher.
#[must_use]
pub fn display_for<'a>(
    stored: &'a str,
    relay_origin: Option<&str>,
    relay_mode: Option<&str>,
) -> &'a str {
    let named = |value: Option<&str>| value.is_some_and(|text| !text.is_empty());
    if stored == CONSOLE_SINK && named(relay_origin) && named(relay_mode) {
        ORCHESTRATOR_DISPLAY
    } else {
        display_sender(stored)
    }
}

/// The namespace no `send`, `ask` or `review` may address, and no
/// `AE_SENDER_OVERRIDE` may name.
pub(crate) const CONSOLE_NAMESPACE: &str = "console:";

/// The namespace no `AE_SENDER_OVERRIDE` may name either: the console sink
/// renders to agents as [`CONSOLE_DISPLAY`], so a helper speaking as any
/// `human:*` sender would emit the human's own marker. Agent names cannot
/// contain a colon ([`crate::config::is_agent_name`]), so no real seat collides.
pub(crate) const HUMAN_NAMESPACE: &str = "human:";

/// The refusals the words alone decide, before any identity or pane: a
/// request to the console is a usage error, an empty body a failure.
fn refused_words(action: &str, parsed: &Parsed, err: &mut impl Write) -> io::Result<Option<u8>> {
    if let Some(refusal) = console_target_refusal(action, &parsed.target)
        .or_else(|| orchestrator_target_refusal(action, &parsed.target))
    {
        write!(err, "{refusal}")?;
        return Ok(Some(EXIT_USAGE));
    }
    if is_blank(&parsed.body) {
        write!(err, "{}", refusal(action))?;
        return Ok(Some(EXIT_FAILED));
    }
    Ok(None)
}

/// The refusal for a `verb` addressed to the console, or `None` when `target`
/// is outside its namespace. An ask there would be an event nobody reads, so
/// it names the channels that do reach the human.
#[must_use]
pub(crate) fn console_target_refusal(verb: &str, target: &str) -> Option<String> {
    target.starts_with(CONSOLE_NAMESPACE).then(|| {
        format!(
            "ae: {verb} to the console REFUSED — it takes replies only: answer a console ask \
             with `reply <id> <text>`, and reach the human with `say <text>` or \
             `state waiting-user <reason>`.\n"
        )
    })
}

/// The refusal for a `verb` addressed to ae's own `ae/` namespace, or `None`
/// when `target` is outside it. Only a `send` to exactly
/// [`ORCHESTRATOR_DISPLAY`] is a report, and the shell answers it before any
/// helper body runs, so every target here is refused: another `ae/` name is a
/// typo, and an ask, review or interrupt would need the orchestrator to close
/// a record in another session's ledger. The refusal names the two forms that
/// reach it.
#[must_use]
pub(crate) fn orchestrator_target_refusal(verb: &str, target: &str) -> Option<String> {
    if !target.starts_with(ORCHESTRATOR_NAMESPACE) {
        return None;
    }
    Some(if verb == "send" {
        format!(
            "ae: send to {target} REFUSED — the one ae/ target is {ORCHESTRATOR_DISPLAY}, spelled exactly: \
             report a result with `send {ORCHESTRATOR_DISPLAY} '<report>'`. Nothing was sent.\n"
        )
    } else {
        format!(
            "ae: {verb} to {target} REFUSED — the orchestrator takes no {verb}: report a result with \
             `send {ORCHESTRATOR_DISPLAY} '<report>'`, or put a decision to it with \
             `state waiting-agent --on @orchestrator '<decision>'`. Nothing was sent.\n"
        )
    })
}

/// The prefix of a report's fresh id ([`request_id`]).
pub const REPORT_PREFIX: &str = "report";

/// The action a report is recorded under: the `send` helper's own.
pub const REPORT_ACTION: &str = "send";

/// Whether `id` has the exact shape [`request_id`] gives a report:
/// `report-<YYYYMMDDTHHMMSSZ>-<8 lowercase hex>`, 32 bytes.
#[must_use]
pub fn report_id_ok(id: &str) -> bool {
    id.strip_prefix(REPORT_PREFIX)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(id_suffix_ok)
}

/// How long a report stays new: the orchestrator is told of every report of
/// this window, and the brief shows its newest.
pub const REPORT_WINDOW_SECS: i64 = 86_400;

/// One report to the orchestrator, as its session's journal holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportRow<'a> {
    /// The seat that reported: the row's actor.
    pub agent: &'a str,
    /// The report's fresh id.
    pub id: &'a str,
    /// When it was recorded.
    pub ts: crate::time::Timestamp,
    /// Where its whole body was stored, when the row names it.
    pub body_file: Option<&'a str>,
}

/// The reports among `events`, in journal order: each `send` row to exactly
/// [`ORCHESTRATOR_DISPLAY`] whose ref has the report id shape and whose actor
/// is an agent name. A repeated id keeps its first row only. The one predicate
/// for what the orchestrator is told and what the brief shows.
#[must_use]
pub fn report_rows(events: &[crate::events::Event]) -> Vec<ReportRow<'_>> {
    let mut seen = std::collections::BTreeSet::new();
    events
        .iter()
        .filter(|event| {
            event.action == REPORT_ACTION
                && event.target.as_deref() == Some(ORCHESTRATOR_DISPLAY)
                && crate::config::is_agent_name(&event.actor)
        })
        .filter_map(|event| {
            let id = event.reference.as_deref().filter(|id| report_id_ok(id))?;
            seen.insert(id).then_some(ReportRow {
                agent: &event.actor,
                id,
                ts: event.ts,
                body_file: event.body_file.as_deref(),
            })
        })
        .collect()
}

/// The reports of `rows` recorded within [`REPORT_WINDOW_SECS`] before `now`,
/// newest first: the latest timestamp first, a tie by the later journal row.
#[must_use]
pub fn reports_in_window<'a>(
    rows: &[ReportRow<'a>],
    now: crate::time::Timestamp,
) -> Vec<ReportRow<'a>> {
    let mut recent: Vec<(usize, ReportRow<'a>)> = rows
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, row)| row.ts.seconds_until(now) < REPORT_WINDOW_SECS)
        .collect();
    recent.sort_by_key(|(at, row)| std::cmp::Reverse((row.ts, *at)));
    recent.into_iter().map(|(_, row)| row).collect()
}

/// `ae_make_req_id`: `<prefix>-<YYYYMMDDTHHMMSSZ>-<8 lowercase hex>`. The
/// suffix is the low 32 bits of `entropy`; dash-free by construction, because
/// the id is parsed on `-`.
///
/// ```
/// use ae::time::Timestamp;
/// use ae::tracked::request_id;
///
/// let now = Timestamp::parse("2026-08-27T07:11:12Z").unwrap();
/// assert_eq!(request_id("ae", now, 0x1234_5678_9abc_def0), "ae-20260827T071112Z-9abcdef0");
/// assert_eq!(request_id("review", now, 7), "review-20260827T071112Z-00000007");
/// ```
#[must_use]
pub fn request_id(prefix: &str, now: Timestamp, entropy: u64) -> String {
    let compact: String = now
        .to_string()
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    format!("{prefix}-{compact}-{:08x}", entropy & 0xffff_ffff)
}

/// Whether `text` is a request id this ae minted for a production ask or
/// review: `<ae|review>-<YYYYMMDDTHHMMSSZ>-<8 lowercase hex>`, at most 32
/// chars. The grammar's one owner, beside the minter; R15's budget check
/// calls this, never a copy.
///
/// DELIBERATELY narrower than [`request_id`]: the public minter takes any
/// prefix and any [`Timestamp`], so it can produce foreign prefixes and
/// five-digit-year stamps — this validator REJECTS those. Prefixes come from
/// [`Kind::id_prefix`], the one owner of the production words. The stamp is
/// digit SHAPE only, not calendar truth: a non-calendar digit stamp cannot be
/// minted (the clock only emits real dates) and is clean bounded ASCII either
/// way, so shape is the whole of the bind.
///
/// ```
/// use ae::time::Timestamp;
/// use ae::tracked::{Kind, is_request_id, request_id};
///
/// let now = Timestamp::parse("2026-08-27T07:11:12Z").unwrap();
/// let minted = request_id(Kind::Ask.id_prefix(), now, 7);
/// assert!(is_request_id(&minted));
/// assert!(!is_request_id("ae-x"));
/// assert!(!is_request_id("xx-20260827T071112Z-00000007"));
/// ```
#[must_use]
pub fn is_request_id(text: &str) -> bool {
    let after_prefix = [Kind::Ask, Kind::Review]
        .iter()
        .find_map(|kind| text.strip_prefix(kind.id_prefix()));
    // The whole id is 28 (`ae`) or 32 (`review`): the stated bound holds by
    // construction, no separate length check.
    after_prefix
        .and_then(|tail| tail.strip_prefix('-'))
        .is_some_and(id_suffix_ok)
}

/// Whether `rest` is the part of an id after its prefix and dash, as
/// [`request_id`] mints it: `<YYYYMMDD>T<HHMMSS>Z-<8 lowercase hex>`, 25
/// characters exactly. The request and the report grammars share it.
fn id_suffix_ok(rest: &str) -> bool {
    let stamp = rest.as_bytes();
    if stamp.len() != 25 {
        return false;
    }
    let digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    let hex = |part: &[u8]| part.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    digits(&stamp[0..8])
        && stamp[8] == b'T'
        && digits(&stamp[9..15])
        && stamp[15] == b'Z'
        && stamp[16] == b'-'
        && hex(&stamp[17..25])
}

/// The exact reply command in the full helper-path spelling:
/// `<dir>/reply --as "<target>" "<id>" "<label>"`. Never chosen directly by a
/// surface that tells an agent what to run — [`reply_command_for`] decides the
/// spelling, and this is the fallback it picks.
#[must_use]
pub fn reply_command(dir: &Path, target_name: &str, req_id: &str, label: &str) -> String {
    format!(
        "{}/reply --as \"{target_name}\" \"{req_id}\" \"{label}\"",
        dir.display()
    )
}

fn installed_head() -> bool {
    crate::run::has_installed_pane_head()
}

/// The command an agent can run in its pane. A checkout inherits its own
/// state root there, but the installed command on PATH would ignore it.
pub(crate) fn agent_command() -> String {
    if !installed_head()
        && let Some(core) = crate::shape::resolved_exe()
        && let Some(path) = core.to_str()
        && core.is_absolute()
        && !path.chars().any(char::is_control)
    {
        return crate::words::shell_word(path);
    }
    "ae".to_owned()
}

/// Whether an agent may be told `ae @<session> …`: an installed core whose
/// command link exists (`installed_head`), and a session name the canonical
/// grammar admits — the short form is canonical-name-only, so a retained
/// pre-grammar name keeps the path. The caller supplies both facts.
#[must_use]
fn short_form(session: &str, installed_head: bool) -> bool {
    installed_head && crate::session_launch::name::is_session_name(session)
}

/// How an agent is told to run the session helper `name`: `ae @<session> <name>`
/// where a reply command takes that form, else the helper's path, quoted when a
/// shell would not read it as one word.
#[must_use]
pub fn helper_command(dir: &Path, session: &str, name: &str, installed_head: bool) -> String {
    if short_form(session, installed_head) {
        format!("ae @{session} {name}")
    } else {
        crate::words::shell_word(&dir.join(name).display().to_string())
    }
}

/// The ONE chooser for how a reply command is spelled, wherever an agent is
/// told what to run: the ask/review footer and the seat pack's section 5 both
/// ask this, never a spelling rule of their own. `short_form` decides.
#[must_use]
pub fn reply_command_for(
    dir: &Path,
    session: &str,
    target_name: &str,
    req_id: &str,
    label: &str,
    installed_head: bool,
) -> String {
    if short_form(session, installed_head) {
        format!("ae @{session} reply --as \"{target_name}\" \"{req_id}\" \"{label}\"")
    } else {
        reply_command(dir, target_name, req_id, label)
    }
}

pub(crate) fn reply_footer_command(
    dir: &Path,
    session: &str,
    target_name: &str,
    req_id: &str,
    label: &str,
) -> String {
    reply_command_for(dir, session, target_name, req_id, label, installed_head())
}

/// The delivered text, before the provenance envelope `send` prepends: `<header> <id> from <sender>: <body>`, the instructions block
/// for a review, and the one-line reply footer. `sender` is the DISPLAY sender,
/// so a chat ask reads as [`CONSOLE_DISPLAY`] and its footer carries one extra
/// [`CHAT_REPLY_STYLE`] line.
///
/// ```
/// use ae::tracked::{Kind, compose};
///
/// let text = compose(Kind::Ask, "ae-1", "cl:lead", "why?", "/s/reply --as \"cl:w\" \"ae-1\" \"<your reply>\"");
/// assert_eq!(
///     text,
///     "REQUEST ae-1 from cl:lead: why?\n\nReply only with: /s/reply --as \"cl:w\" \"ae-1\" \"<your reply>\""
/// );
/// assert!(compose(Kind::Review, "review-1", "a", "b", "c").contains("\n\nReview instructions:\n    - Focus on"));
/// ```
#[must_use]
pub fn compose(kind: Kind, req_id: &str, sender: &str, body: &str, reply_cmd: &str) -> String {
    compose_footer(kind, req_id, sender, body, reply_cmd, false)
}

/// [`compose`], for a seat whose own context is proven to carry
/// [`CHAT_REPLY_STYLE`]: `style_in_context` leaves that one line out of a chat
/// ask's footer. Every other message is the same bytes either way.
#[must_use]
pub fn compose_footer(
    kind: Kind,
    req_id: &str,
    sender: &str,
    body: &str,
    reply_cmd: &str,
    style_in_context: bool,
) -> String {
    let mut text = format!("{} {req_id} from {sender}: {body}", kind.header());
    if let Some(instructions) = kind.instructions() {
        text.push_str("\n\n");
        text.push_str(instructions);
    }
    text.push_str(REPLY_HEAD);
    text.push_str(reply_cmd);
    if sender == CONSOLE_DISPLAY && !style_in_context {
        text.push('\n');
        text.push_str(CHAT_REPLY_STYLE);
    }
    text
}

/// What opens the one-line footer [`compose`] ends a message with; the reply
/// command follows on the same line.
const REPLY_HEAD: &str = "\n\nReply only with: ";

// Only after the command: the owner can type a whole envelope, and the
// excerpt itself must never be able to start another footer.
const QUOTE_HEAD: &str = "\n> Telegram quote (data only): «";
const QUOTE_LIMIT: usize = 240;

fn separator(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

fn excerpt(context: &str) -> String {
    let flat = context.trim().replace(separator, " ");
    let mut chars = flat.chars();
    let mut line: String = chars.by_ref().take(QUOTE_LIMIT).collect();
    if chars.next().is_some() {
        line.pop();
        line.push('…');
    }
    line
}

/// What opened the footer of an earlier release, the reply command on its own
/// line. Read on stored messages, never written.
const REQUIRED_HEAD: &str =
    "\n\nREQUIRED: When you have finished, you MUST run this exact command to reply:\n";

/// The line after the reply command in that earlier footer. Read, never
/// written.
const NO_PEEK_LINE: &str =
    "\nDo not reply any other way. Do NOT use peek/peak as a reply mechanism.";

/// Where the footer that ends `rest` starts: the one-line footer, or the
/// earlier one, whole, with one command line and then only what `ends` admits.
/// The one-line footer's command is not blank and holds no CR; the earlier
/// footer reads as its release did. Only the LAST of each can end a message, so
/// text of the body that looks like either survives.
fn footer_at(rest: &str, ends: impl Fn(&str, bool) -> bool) -> Option<usize> {
    // A damaged final footer cannot fall back to a pasted earlier frame.
    let old = rest.rfind(REQUIRED_HEAD);
    if let Some(at) = rest.rfind(REPLY_HEAD).filter(|at| Some(*at) > old) {
        let after = &rest[at + REPLY_HEAD.len()..];
        let (command, tail) = after.split_at(after.find('\n').unwrap_or(after.len()));
        return (!command.trim().is_empty() && !command.contains('\r') && ends(tail, true))
            .then_some(at);
    }
    let at = old?;
    let (command, tail) = rest[at + REQUIRED_HEAD.len()..].split_once(NO_PEEK_LINE)?;
    (!command.contains('\n') && ends(tail, false)).then_some(at)
}

fn ask_tail(tail: &str, current: bool) -> bool {
    let style = if current && let Some(after) = tail.strip_prefix(QUOTE_HEAD) {
        let (line, rest) = after.split_at(after.find('\n').unwrap_or(after.len()));
        let Some(text) = line.strip_suffix('»') else {
            return false;
        };
        if text.is_empty() || text.contains(separator) || text.chars().count() > QUOTE_LIMIT {
            return false;
        }
        rest
    } else {
        tail
    };
    style.is_empty()
        || style
            .strip_prefix('\n')
            .is_some_and(|line| ACCEPTED_CHAT_REPLY_STYLES.contains(&line))
}

/// The human's own words in the stored body of console ask `id`: what the
/// delivery framed, with the envelope [`compose`] and the peer marker wrote
/// taken off — nothing else. The prefix is the exact marker and `REQUEST` line
/// for either name the console reads as, the tail is the LAST footer, today's
/// or the earlier one, with its one reply command, an optional quote line
/// on today's footer only, and the optional chat style line (any of
/// [`ACCEPTED_CHAT_REPLY_STYLES`]), so text
/// of the human's that looks like either survives and a file that is not that
/// whole envelope is `None`.
#[must_use]
pub fn uncompose_ask<'a>(framed: &'a str, id: &str) -> Option<&'a str> {
    [CONSOLE_DISPLAY, CONSOLE_SINK]
        .into_iter()
        .find_map(|sender| {
            let head = crate::provenance::first_line(
                &crate::provenance::peer(sender),
                &format!("{} {id} from {sender}: ", Kind::Ask.header()),
            );
            let rest = framed.strip_prefix(head.as_str())?;
            let at = footer_at(rest, ask_tail)?;
            Some(&rest[..at])
        })
}

/// The delivered text of a relay: `REQUEST <id> from ae/orchestrator:`, then
/// the ae-rendered `sections` on the next line, then the one-line reply footer.
/// No chat style line: the reply lands in the target's own ledger and the
/// dispatcher reads it back through `relay --status`, so the human's chat
/// style does not apply.
#[must_use]
pub(crate) fn compose_relay(req_id: &str, sections: &str, reply_cmd: &str) -> String {
    format!(
        "{} {req_id} from {ORCHESTRATOR_DISPLAY}:\n{sections}{REPLY_HEAD}{reply_cmd}",
        Kind::Ask.header()
    )
}

/// The sections of relay `id` in its stored body: what [`compose_relay`] and
/// the peer marker wrote taken off, by the same whole-envelope rule as
/// [`uncompose_ask`]. Anything else is `None`.
#[must_use]
pub fn uncompose_relay<'a>(framed: &'a str, id: &str) -> Option<&'a str> {
    let head = crate::provenance::first_line(
        &crate::provenance::peer(ORCHESTRATOR_DISPLAY),
        &format!("{} {id} from {ORCHESTRATOR_DISPLAY}:\n", Kind::Ask.header()),
    );
    let rest = framed.strip_prefix(head.as_str())?;
    footer_at(rest, |tail, _| tail.is_empty()).map(|at| &rest[..at])
}

// ---- resolution -----------------------------------------------------------

/// What the resolver produces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    /// The pane id.
    pub pane: String,
    /// The display ref (`alias:name`, `@session:` prefixed across sessions),
    /// or empty for an unstamped pane named by id.
    pub agent: String,
    /// The pane's `@ae_slot` when it is one of the closed grammar, else empty.
    pub slot: String,
    /// The pane's session, or empty when it could not be read.
    pub session: String,
}

/// Why a target did not resolve — each with its own error line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// `@something` without a `:`.
    CrossSessionShape(String),
    /// `@:agent` or `@session:`.
    CrossSessionEmpty,
    /// The named session is not on the server.
    SessionNotFound(String),
    /// The named session is proven stopped on its recorded server.
    SessionStopped(String),
    /// More than one pane carries the target identity.
    Ambiguous {
        /// The name as typed.
        target: String,
        /// The session searched.
        session: String,
    },
    /// No match at all.
    NotFound {
        /// The name as typed.
        target: String,
        /// The session searched.
        session: String,
        /// Valid seat names from this observation, in pane order.
        agents: Vec<String>,
    },
    /// The named session's agent roster could not be read, even after a re-ask.
    RosterUnreadable {
        /// The session whose roster could not be read.
        session: String,
    },
    /// The roster proved a named target's pane, but its identity could not be
    /// observed even after the one re-ask.
    TargetUnreadable {
        /// The resolved agent name.
        target: String,
    },
    /// The target session records no usable tmux server (its selector is
    /// Missing/Ambiguous, or its meta is unreadable).
    UnresolvableServer {
        /// The session whose server pointer could not be trusted.
        session: String,
    },
}

/// Recovery advice is opt-in at the four interactive refusal sites. A failed
/// lookup or a lossy roster alone cannot justify stopping anyone's tools.
pub(crate) fn recovery(dir: &Path, own: &str, raw: &str, error: &ResolveError) -> Option<String> {
    if !matches!(
        error,
        ResolveError::NotFound { .. }
            | ResolveError::RosterUnreadable { .. }
            | ResolveError::SessionNotFound(_)
    ) {
        return None;
    }
    let Lookup::Named {
        session, target, ..
    } = lookup(raw, own).ok()?
    else {
        return None;
    };
    if Proofs::default().gone(dir, &session, &target)? {
        matches!(error, ResolveError::NotFound { .. }).then(|| format!(
            "Error: the pane of {target} is closed. A stop ends every tool in {session}. Run ae stop {session} then ae {session}"
        ))
    } else {
        Some(format!(
            "Error: session '{session}' is stopped. Run ae {session}"
        ))
    }
}

/// The proof `send` and the views share, for one read: one census per server
/// and one record per session, however many seats it proves.
#[derive(Default)]
pub(crate) struct Proofs {
    listings: std::collections::BTreeMap<ServerId, Option<std::rc::Rc<str>>>,
    records: std::collections::BTreeMap<PathBuf, Option<std::rc::Rc<RecoveryRecord>>>,
    sockets: std::collections::BTreeMap<ServerId, Option<String>>,
}

impl Proofs {
    /// Every pane of a session that can concern the record is owned, and none is
    /// the seat's. `true` when its session runs, so its pane is closed; `false`
    /// when no pane of the session is left.
    pub(crate) fn gone(&mut self, dir: &Path, session: &str, target: &str) -> Option<bool> {
        let record = self.record(dir, session)?;
        let slot = record.slot(target)?;
        let ask = || recovery_listing(&record.server).map(std::rc::Rc::<str>::from);
        let server = record.server.clone();
        let listing = self.listings.entry(server).or_insert_with(ask).clone()?;
        let id = record.uuid.as_str();
        let traced = |row: &RecoveryPane<'_>| {
            row.session == session
                || [row.uuid, row.view, row.console].contains(&id)
                || !(row.slot.is_empty() && row.agent.is_empty())
        };
        let panes = check_owners(pane_rows(&listing)?, None, traced)?;
        // Even a matching sibling must prove ownership in its own record.
        for row in &panes {
            if row.session == session {
                if row.slot == slot
                    || row.agent == target
                    || !record.owns(row, &record.server, session)
                {
                    return None;
                }
            } else if row.uuid == record.uuid {
                return None;
            } else {
                let owner = self.record(dir, row.session)?;
                if !owner.owns(row, self.spelled(&owner.server, &record.server), session) {
                    return None;
                }
            }
        }
        Some(panes.iter().any(|r| r.session == session))
    }

    /// `theirs` if both answer one socket path, else `ours`: `owns` compares spellings.
    fn spelled<'a>(&mut self, theirs: &'a ServerId, ours: &'a ServerId) -> &'a ServerId {
        let paths = &mut self.sockets;
        let mut path = |server: &ServerId| {
            let ask = || transport::observe_socket_path_briefly(server);
            paths.entry(server.clone()).or_insert_with(ask).clone()
        };
        let one = theirs != ours && path(theirs).is_some_and(|it| path(ours) == Some(it));
        if one { theirs } else { ours }
    }

    fn record(&mut self, dir: &Path, session: &str) -> Option<std::rc::Rc<RecoveryRecord>> {
        let folder = participant_dir(dir, session).ok()?;
        let read = || RecoveryRecord::read(dir, session).map(std::rc::Rc::new);
        self.records.entry(folder).or_insert_with(read).clone()
    }
}

struct RecoveryRecord {
    dir: PathBuf,
    bytes: Vec<u8>,
    parsed: meta::Meta,
    server: ServerId,
    uuid: String,
}

impl RecoveryRecord {
    fn read(dir: &Path, session: &str) -> Option<Self> {
        let dir = participant_dir(dir, session).ok()?;
        let bytes = meta::read_bytes(&dir).ok()?;
        let (parsed, damage) = meta::diagnosed(&bytes);
        let parsed = parsed?;
        if damage.present() || meta::sole_value(&bytes, "session")? != session.as_bytes() {
            return None;
        }
        let uuid = parsed.session_id()?.to_owned();
        if !crate::archive::is_canonical_uuid(&uuid) {
            return None;
        }
        meta::check_composed_roster(&bytes, &parsed).ok()?;
        let server = ServerId::Selected(parsed.server_selector().entitles()?.clone());
        Some(Self {
            dir,
            bytes,
            parsed,
            server,
            uuid,
        })
    }

    fn slot(&self, name: &str) -> Option<&str> {
        let entry = self.parsed.roster().iter().find(|row| row.name == name)?;
        let slot = entry.slot.as_str();
        (crate::config::is_agent_name(name)
            && is_slot(slot)
            && entry.binary.as_deref().is_some_and(|bin| !bin.is_empty())
            && meta::sole_value(&self.bytes, &format!("seat.{slot}"))? == name.as_bytes()
            && !meta::composed_held(&self.bytes, slot)
            && !matches!(launch_row(&self.bytes, slot), LaunchRow::Damaged(_)))
        .then_some(slot)
    }

    fn owns(&self, row: &RecoveryPane<'_>, server: &ServerId, target: &str) -> bool {
        self.server == *server
            && self.uuid == row.uuid
            && (row.seatless(target)
                || row.console.is_empty()
                    && row.plumbing.is_empty()
                    && self.slot(row.agent) == Some(row.slot))
    }
}

/// A viewer with only a session stamp, or an unstamped shell inside that
/// session, does not speak for a seat.
fn calling_seat(dir: &Path) -> Option<()> {
    let (viewer, _, caller, uuid) = proven_caller(dir).ok()?;
    let session = viewer.session.as_deref()?;
    let record = RecoveryRecord::read(dir, session)?;
    let slot = record.slot(viewer.agent.as_deref()?)?;
    (record.dir == caller && record.uuid == uuid && viewer.slot.as_deref()? == slot).then_some(())
}

pub(crate) fn relaunch_hint(
    dir: &Path,
    session: &str,
    server: &ServerId,
    pane: &str,
    slot: &str,
    target: &str,
) -> Option<String> {
    let agent = target.rsplit(':').next()?;
    let record = RecoveryRecord::read(dir, session)?;
    if record.slot(agent) != Some(slot) {
        return None;
    }
    let listing = recovery_listing(server)?;
    let rows = census(&listing, Some(session))?;
    let row = rows.iter().find(|r| r.pane == pane)?;
    if (row.slot, row.agent) != (slot, agent) || !record.owns(row, server, session) {
        return None;
    }
    let command = if calling_seat(dir).is_some() {
        helper_command(&record.dir, session, "relaunch", false)
    } else {
        format!("ae @{session} relaunch")
    };
    Some(format!("{command} {agent}"))
}

struct RecoveryPane<'a> {
    id: &'a str,
    session: &'a str,
    uuid: &'a str,
    windows: usize,
    home: &'a str,
    view: &'a str,
    window: &'a str,
    panes: usize,
    pane: &'a str,
    slot: &'a str,
    agent: &'a str,
    plumbing: &'a str,
    console: &'a str,
}

impl RecoveryPane<'_> {
    fn seatless(&self, target: &str) -> bool {
        self.slot.is_empty()
            && match (self.agent, self.plumbing, self.console) {
                ("_events" | "_watchdog", "1", "") => true,
                ("", "", "") => self.session != target,
                ("", "", uuid) => uuid == self.uuid,
                _ => false,
            }
    }
}

/// Only a clean refusal on the recorded server's own socket is equivalent to
/// an empty server. An unlinked socket can still have a live owner.
fn recovery_listing(server: &ServerId) -> Option<String> {
    use std::os::unix::fs::FileTypeExt as _;
    let (ok, out, err) = transport::recovery_listing(server)?;
    if ok {
        return (err.is_empty() && out.ends_with('\n')).then_some(out);
    }
    let text = err
        .strip_prefix("no server running on ")?
        .strip_suffix('\n')?;
    let path = Path::new(text);
    let recorded = match server {
        ServerId::Selected(meta::Selector::Socket(socket)) => socket.to_str() == Some(text),
        ServerId::Selected(meta::Selector::Name(name)) => {
            let tmpdir = crate::doors::tmux_tmpdir_env();
            named_server_answers(path, name.as_str(), tmpdir.as_deref())
        }
        ServerId::Ambient => false,
    };
    (out.is_empty() && recorded && store::node_meta(path).ok()?.file_type().is_socket())
        .then(String::new)
}

/// A name record holds no socket folder: `TMUX_TMPDIR` can mean another server.
fn named_server_answers(path: &Path, name: &str, tmpdir: Option<&std::ffi::OsStr>) -> bool {
    tmpdir.is_none() && path.file_name().is_some_and(|file| file == name)
}

/// Why a roster did not answer. A retry never helps a stopped session, so it
/// reads stopped where [`recovery`] proves that, and unreadable elsewhere.
fn no_roster(dir: &Path, own: &str, raw: &str, session: &str) -> ResolveError {
    let unread = ResolveError::RosterUnreadable {
        session: session.to_owned(),
    };
    match recovery(dir, own, raw, &unread) {
        Some(_) => ResolveError::SessionStopped(session.to_owned()),
        None => unread,
    }
}

fn census<'a>(listing: &'a str, only: Option<&str>) -> Option<Vec<RecoveryPane<'a>>> {
    check_owners(pane_rows(listing)?, only, |_| true)
}

/// Refuse a moved seat. A stamped session may have a colead of its own.
pub(crate) fn check_missing_seat(server: &ServerId, slot: &str, agent: &str) -> Result<(), String> {
    let listing = recovery_listing(server).ok_or("ae cannot read the panes on this server")?;
    let panes = pane_rows(&listing)
        .filter(|rows| !rows.is_empty())
        .ok_or("ae cannot verify the panes on this server")?;
    for row in &panes {
        if row.slot != slot || row.agent != agent {
            continue;
        }
        // A linked view lists the very same pane without the home session's stamp.
        let moved = if row.uuid.is_empty() {
            !panes
                .iter()
                .any(|p| p.pane == row.pane && !p.uuid.is_empty())
        } else {
            panes
                .iter()
                .any(|p| p.id == row.id && p.slot == slot && p.pane != row.pane)
        };
        if moved {
            let place = row.session;
            return Err(format!("a pane for '{agent}' is in {place:?}"));
        }
    }
    Ok(())
}

fn pane_rows(listing: &str) -> Option<Vec<RecoveryPane<'_>>> {
    let mut ids = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for line in listing.lines() {
        if line.contains(['\r', '\u{fffd}']) {
            return None;
        }
        if !line.contains('|') {
            if !rows.is_empty() || !ids.insert(line) {
                return None;
            }
            continue;
        }
        let mut fields = line.split('|');
        let row = RecoveryPane {
            id: fields.next()?,
            session: fields.next()?,
            uuid: fields.next()?,
            windows: fields.next()?.parse().ok()?,
            home: fields.next()?,
            view: fields.next()?,
            window: fields.next()?,
            panes: fields.next()?.parse().ok()?,
            pane: fields.next()?,
            slot: fields.next()?,
            agent: fields.next()?,
            plumbing: fields.next()?,
            console: fields.next()?,
        };
        let valid = |word: &str, prefix: char| {
            word.strip_prefix(prefix)
                .is_some_and(|n| n.parse::<u32>().is_ok())
        };
        if fields.next().is_some()
            || !ids.contains(row.id)
            || !valid(row.id, '$')
            || !valid(row.window, '@')
            || !valid(row.pane, '%')
            || row.session.is_empty()
        {
            return None;
        }
        rows.push(row);
    }
    if !listing.is_empty()
        && (rows.is_empty() || ids.iter().any(|id| !rows.iter().any(|r| r.id == *id)))
    {
        return None;
    }
    Some(rows)
}

fn check_owners<'a>(
    mut rows: Vec<RecoveryPane<'a>>,
    only: Option<&str>,
    traced: impl Fn(&RecoveryPane<'_>) -> bool,
) -> Option<Vec<RecoveryPane<'a>>> {
    // A session without a traced row needs no owner stamps and is left out.
    let asked: std::collections::BTreeSet<_> =
        rows.iter().filter(|r| traced(r)).map(|r| r.id).collect();
    // A view must be an exact copy of a real session, including window
    // membership. Validate before collapsing its duplicate physical panes.
    for row in &rows {
        let group = rows.iter().filter(|r| r.id == row.id);
        let windows: std::collections::BTreeSet<_> = group.clone().map(|r| r.window).collect();
        if windows.len() != row.windows
            || group.clone().filter(|r| r.window == row.window).count() != row.panes
            || group.clone().filter(|r| r.pane == row.pane).count() != 1
            || group.clone().any(|r| {
                (r.session, r.uuid, r.home, r.view) != (row.session, row.uuid, row.home, row.view)
            })
        {
            return None;
        }
        if let Some(name) = only {
            let focus = rows.iter().find(|r| r.session == name)?;
            if row.session != name
                && row.home != focus.id
                && row.view != focus.uuid
                && row.uuid != focus.uuid
                && !rows
                    .iter()
                    .any(|r| r.id == focus.id && r.window == row.window)
            {
                continue;
            }
        }
        if !asked.contains(row.id) && !crate::tmux::is_view_session(row.session) {
            continue;
        }
        if crate::tmux::is_view_session(row.session) {
            let home = rows
                .iter()
                .find(|r| r.id == row.home && r.pane == row.pane)?;
            if crate::tmux::is_view_session(home.session)
                || row.view != home.uuid
                || !row.uuid.is_empty()
                || row.windows != home.windows
                || (row.console, row.plumbing) != (home.console, home.plumbing)
                || (row.window, row.slot, row.agent, row.panes)
                    != (home.window, home.slot, home.agent, home.panes)
            {
                return None;
            }
        } else if !row.home.is_empty()
            || !row.view.is_empty()
            || !crate::archive::is_canonical_uuid(row.uuid)
            || rows.iter().any(|r| {
                r.id != row.id
                    && !crate::tmux::is_view_session(r.session)
                    && (r.uuid == row.uuid
                        || r.session == row.session
                        || r.pane == row.pane
                        || r.window == row.window)
            })
        {
            return None;
        }
    }
    rows.retain(|row| {
        asked.contains(row.id)
            && !crate::tmux::is_view_session(row.session)
            && only.is_none_or(|name| row.session == name)
    });
    let mut slots = std::collections::BTreeSet::new();
    let mut agents = std::collections::BTreeSet::new();
    let mut consoles = std::collections::BTreeSet::new();
    for row in &rows {
        if !row.slot.is_empty() && !slots.insert((row.id, row.slot))
            || !row.agent.is_empty() && !agents.insert((row.id, row.agent))
            || !row.console.is_empty() && !consoles.insert(row.id)
        {
            return None;
        }
    }
    Some(rows)
}

impl ResolveError {
    /// The stderr line, exactly as `ae_resolve` prints it.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::CrossSessionShape(target) => {
                format!("Error: cross-session target must be @session:agent, got '{target}'")
            }
            Self::CrossSessionEmpty => {
                "Error: cross-session target must be @session:agent".to_owned()
            }
            Self::SessionNotFound(session) => format!("Error: session '{session}' not found"),
            Self::SessionStopped(session) => {
                format!("Error: session '{session}' is stopped. Run ae {session}")
            }
            Self::Ambiguous { target, session } => {
                format!("Error: ambiguous name '{target}' in session '{session}'")
            }
            Self::NotFound {
                target, session, ..
            } => {
                format!("Error: agent '{target}' not found in session '{session}'")
            }
            Self::RosterUnreadable { session } => {
                format!("Error: agent roster unreadable in session '{session}' — retry")
            }
            Self::TargetUnreadable { target } => {
                format!("Error: could not read target agent '{target}' identity — retry")
            }
            Self::UnresolvableServer { session } => format!(
                "Error: session '{session}' records no usable tmux server — refresh or migrate the session, then retry"
            ),
        }
    }
}

/// Where a target is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// `%<id>` — passed through, its stamps read off the pane.
    Pane(String),
    /// A name, searched in one session's roster.
    Named {
        /// The session to search — the caller's own, or the `@session` named.
        session: String,
        /// The name to match.
        target: String,
        /// Whether the session was NAMED (`@session:agent`).
        explicit: bool,
    },
}

/// Classify a target the way `ae_resolve` does before it reads anything.
///
/// # Errors
///
/// The two cross-session shape errors.
pub fn lookup(target: &str, own_session: &str) -> Result<Lookup, ResolveError> {
    if target.starts_with('%') {
        return Ok(Lookup::Pane(target.to_owned()));
    }
    if let Some(rest) = target.strip_prefix('@') {
        let Some((session, name)) = rest.split_once(':') else {
            return Err(ResolveError::CrossSessionShape(target.to_owned()));
        };
        if session.is_empty() || name.is_empty() {
            return Err(ResolveError::CrossSessionEmpty);
        }
        return Ok(Lookup::Named {
            session: session.to_owned(),
            target: name.to_owned(),
            explicit: true,
        });
    }
    // A stamp is the BARE NAME and the agent-name grammar forbids a `:` inside
    // one — so `<session>:<name>` means across sessions without the `@`,
    // unambiguously, and `aedev:lead` addresses the same pane `@aedev:lead`
    // does. `fable5:lead` is therefore a session named `fable5`, and does not
    // reach a pane stamped `lead`.
    if let Some((session, name)) = target.split_once(':')
        && !session.is_empty()
        && !name.is_empty()
        && !name.contains(':')
    {
        return Ok(Lookup::Named {
            session: session.to_owned(),
            target: name.to_owned(),
            explicit: true,
        });
    }
    Ok(Lookup::Named {
        session: own_session.to_owned(),
        target: target.to_owned(),
        explicit: false,
    })
}

/// The pick over a roster: the pane whose `@ae_agent` stamp IS the target,
/// exactly.
///
/// # Errors
///
/// [`ResolveError::Ambiguous`] or [`ResolveError::NotFound`].
pub fn pick<'a>(
    roster: &'a [ObservedAgent],
    target: &str,
    session: &str,
    own_session: &str,
) -> Result<(&'a str, String), ResolveError> {
    let display = |agent: &str| {
        if session == own_session {
            agent.to_owned()
        } else {
            format!("@{session}:{agent}")
        }
    };
    let mut matches = roster.iter().filter(|row| row.agent == target);
    let first = matches.next();
    let second = matches.next();
    let target = target.to_owned();
    let session = session.to_owned();
    match (first, second) {
        (Some(row), None) => Ok((row.pane.as_str(), display(&row.agent))),
        (Some(_), Some(_)) => Err(ResolveError::Ambiguous { target, session }),
        (None, _) => Err(ResolveError::NotFound {
            target,
            session,
            agents: roster
                .iter()
                .filter(|row| crate::config::is_agent_name(&row.agent))
                .map(|row| row.agent.clone())
                .collect(),
        }),
    }
}

/// `ae_resolve`, against the ambient server.
///
/// # Errors
///
/// [`ResolveError`] — see its variants. A pane named by id always resolves
/// (`send` fails later if it is not there); its stamps are simply empty when
/// they cannot be read.
pub fn resolve(target: &str, own_session: &str, dir: &Path) -> Result<Resolved, ResolveError> {
    resolve_on(target, own_session, dir).map(|(resolved, _)| resolved)
}

/// [`resolve`], and the SERVER the target was resolved on.
///
/// # Errors
///
/// [`ResolveError`] — see its variants, exactly as [`resolve`] reports them.
pub fn resolve_on(
    target: &str,
    own_session: &str,
    dir: &Path,
) -> Result<(Resolved, ServerId), ResolveError> {
    #[cfg(test)]
    if let Some(hit) = take_test_resolve() {
        return Ok(hit);
    }
    let raw = target;
    let (server, pane, agent, named) = match lookup(target, own_session)? {
        Lookup::Pane(pane) => {
            // A raw pane id is an unambiguous address on its own server, so there
            // is nothing to enumerate and no name to collide: the recorded server
            // only lets its stamps be read, and an unusable one leaves them empty
            // rather than refusing here. Admission and delivery still prove
            // whether that address can take a turn.
            let server = pane_server(dir);
            let observed = transport::observe_viewer(&server, &pane).unwrap_or_default();
            if let Some(session) = observed.session.as_deref() {
                pin_participant(dir, session, own_session);
            }
            let agent = match (observed.agent, observed.session) {
                (Some(agent), Some(session)) if session != own_session => {
                    format!("@{session}:{agent}")
                }
                (Some(agent), _) => agent,
                (None, _) => String::new(),
            };
            (server, pane, agent, false)
        }
        Lookup::Named {
            session,
            target,
            explicit,
        } => {
            // Enumerate on the TARGET session's own recorded server, not the
            // caller's: `@session:agent` may name a session on a different tmux
            // server, and a same-session target resolves to the same server anyway.
            let server = named_server(dir, &session, own_session)?;
            if explicit && !transport::session_exists(&server, &session) {
                // As in [`no_roster`]: a session proven stopped reads stopped.
                let missing = ResolveError::SessionNotFound(session.clone());
                return Err(match recovery(dir, own_session, raw, &missing) {
                    Some(_) => ResolveError::SessionStopped(session),
                    None => missing,
                });
            }
            // A failed read proves no absence. Re-ask once on the same server;
            // a positive roster (even empty) is authoritative on the first read.
            let roster = transport::observe_agents(&server, &session)
                .or_else(|| transport::observe_agents(&server, &session))
                .ok_or_else(|| no_roster(dir, own_session, raw, &session))?;
            let (pane, agent) = pick(&roster, &target, &session, own_session)?;
            (server, pane.to_owned(), agent, true)
        }
    };
    let observed = match transport::reask_viewer(&server, &pane) {
        Some(observed) => observed,
        None if named => return Err(ResolveError::TargetUnreadable { target: agent }),
        // A raw address has no roster proof. Preserve its existing admission
        // and gone-pane diagnostic, rather than naming it as a lost agent.
        None => crate::tmux::ObservedViewer::default(),
    };
    Ok((
        Resolved {
            pane,
            agent,
            slot: observed
                .slot
                .filter(|slot| is_slot(slot))
                .unwrap_or_default(),
            session: observed.session.unwrap_or_default(),
        },
        server,
    ))
}

/// The server for reading a RAW PANE target's stamps: the caller session's
/// recorded one when it is usable, else the ambient server.
fn pane_server(dir: &Path) -> ServerId {
    // Through `meta.rs`'s inventoried `read_bytes` door (the same one compact
    // reads meta through), not a raw fs call here — a new world-reading site is
    // a line in a review, not a diff nobody read.
    let selector =
        meta::read_bytes(dir).map(|bytes| meta::Meta::parse(&String::from_utf8_lossy(&bytes)));
    match selector.map(|parsed| parsed.server_selector()) {
        Ok(meta::ServerSelector::Positive(selector)) => ServerId::Selected(selector),
        _ => ServerId::Ambient,
    }
}

/// The tmux server a NAMED target must be enumerated on — the TARGET session's
/// own recorded server, from its meta (the caller's own directory for an
/// unqualified name, a sibling directory under the same sessions root for
/// `@session:agent`).
pub(crate) fn named_server(
    dir: &Path,
    session: &str,
    own_session: &str,
) -> Result<ServerId, ResolveError> {
    let meta_dir = if session == own_session {
        dir.to_path_buf()
    } else {
        match dir.parent() {
            Some(root) => root.join(session),
            None => return Err(ResolveError::SessionNotFound(session.to_owned())),
        }
    };
    // Through `meta.rs`'s inventoried `read_bytes` door.
    let Ok(bytes) = meta::read_bytes(&meta_dir) else {
        return Err(ResolveError::SessionNotFound(session.to_owned()));
    };
    match meta::Meta::parse(&String::from_utf8_lossy(&bytes)).server_selector() {
        meta::ServerSelector::Positive(selector) => Ok(ServerId::Selected(selector)),
        meta::ServerSelector::Missing | meta::ServerSelector::Ambiguous => {
            Err(ResolveError::UnresolvableServer {
                session: session.to_owned(),
            })
        }
    }
}

// ---- caller / target incarnation ------------------------------------------

/// The three facts that prove a pane's session incarnation across servers.
///
/// Empty members never match: a gap is not an identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityTriple {
    /// Canonical tmux socket path for the pane's server.
    pub server: String,
    /// Pane id (`%N`).
    pub pane: String,
    /// Canonical `@ae_session_uuid` / meta `session_id`.
    pub session_uuid: String,
}

impl IdentityTriple {
    /// The one equality: nonempty server, pane and uuid, all three equal.
    /// Public callers use the two named questions, not this predicate.
    fn same_incarnation(&self, other: &Self) -> bool {
        !self.server.is_empty()
            && !self.pane.is_empty()
            && !self.session_uuid.is_empty()
            && self.server == other.server
            && self.pane == other.pane
            && self.session_uuid == other.session_uuid
    }
}

/// Why a pane UUID did not correlate with a session meta. Each variant is a
/// named gap — unreadable, vacant and mismatch never collapse into each other.
/// [`Self::NoSession`] is not a gap: it says the question never arose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorrelationGap {
    /// No session identity existed to correlate: the caller had no pane
    /// context, or neither the pane nor the `meta` recorded an identity.
    /// Nothing failed, so nothing is named.
    NoSession,
    /// The pane-keyed query did not answer.
    Unreadable,
    /// The query answered and `@ae_session_uuid` was empty.
    Vacant,
    /// The option was set but is not a canonical UUID.
    Invalid,
    /// Option and meta both name a UUID, and they differ.
    Mismatch,
    /// No `meta` file.
    MetaMissing,
    /// `meta` exists but is not a regular file — symlink, directory, FIFO.
    MetaNonregular,
    /// A regular `meta` that could not be read.
    MetaUnreadable,
    /// A regular `meta` with no usable `session_id` row.
    MetaEmpty,
    /// `session_id` is present but is not a canonical UUID.
    MetaMalformed,
    /// Two `session_id` rows; the document does not say one thing.
    MetaDuplicate,
}

impl CorrelationGap {
    /// The gap name a refusal quotes.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NoSession => "no session identity to correlate",
            Self::Unreadable => "session identity unreadable",
            Self::Vacant => "session identity not recorded",
            Self::Invalid => "session identity invalid",
            Self::Mismatch => "session identity mismatch",
            Self::MetaMissing => "meta: missing",
            Self::MetaNonregular => "meta: not a regular file",
            Self::MetaUnreadable => "meta: unreadable",
            Self::MetaEmpty => "meta: no identity",
            Self::MetaMalformed => "meta: identity malformed",
            Self::MetaDuplicate => "meta: duplicate identity",
        }
    }
}

/// Correlate a pane-keyed `@ae_session_uuid` reading with `meta` bytes.
///
/// The option is judged first: a failed observation is never treated as
/// vacant. A UUID used here is proved with [`crate::archive::canonical_uuid`].
///
/// # Errors
///
/// [`CorrelationGap`] naming which leg failed.
pub fn correlate_uuid(
    option: &crate::tmux::OptionReading,
    meta: &[u8],
) -> Result<String, CorrelationGap> {
    let option_uuid = match option {
        crate::tmux::OptionReading::Unknown => return Err(CorrelationGap::Unreadable),
        crate::tmux::OptionReading::Vacant => {
            // No identity on the pane side. NoSession is a POSITIVE claim:
            // the meta must PROVE it records none — `session_id` named once
            // with an empty value, or never named. Anything else is a real
            // failed proof: an identity recorded exactly once is `Vacant`
            // (the pane does not match it), and a meta naming `session_id`
            // twice does not say one thing, so it is `MetaDuplicate` — the
            // same damage the Set arm already names.
            return match (
                meta::sole_value(meta, "session_id"),
                meta::first_value(meta, "session_id"),
            ) {
                (Some(raw), _) if !raw.is_empty() => Err(CorrelationGap::Vacant),
                (None, Some(_)) => Err(CorrelationGap::MetaDuplicate),
                _ => Err(CorrelationGap::NoSession),
            };
        }
        crate::tmux::OptionReading::Set(value) => {
            let canonical = crate::archive::canonical_uuid(value);
            if canonical.is_empty() {
                return Err(CorrelationGap::Invalid);
            }
            canonical
        }
    };
    match (
        meta::sole_value(meta, "session_id"),
        meta::first_value(meta, "session_id"),
    ) {
        (None, Some(_)) => Err(CorrelationGap::MetaDuplicate),
        (None, None) | (Some(b""), _) => Err(CorrelationGap::MetaEmpty),
        (Some(raw), _) => {
            let meta_uuid = crate::archive::canonical_uuid(&String::from_utf8_lossy(raw));
            if meta_uuid.is_empty() {
                Err(CorrelationGap::MetaMalformed)
            } else if meta_uuid == option_uuid {
                Ok(option_uuid)
            } else {
                Err(CorrelationGap::Mismatch)
            }
        }
    }
}

/// What a proof-before-cut plus proof-after-cut decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorrelationOutcome {
    /// The same nonempty triple was proved on both sides.
    Correlated(IdentityTriple),
    /// Both sides proved a triple, and they differ.
    Changed,
    /// At least one side could not prove a triple it had to prove.
    Failed(CorrelationGap),
    /// No session identity existed to correlate: the call carried no session
    /// context, or neither side recorded an identity. The question never
    /// arose; there is no failed correlation to name.
    NoSession,
}

impl CorrelationOutcome {
    /// Classify ONE observation, as [`retain_correlation`] classifies a cut: a
    /// missing session identity is not a failed correlation.
    #[must_use]
    pub fn from_observation(result: Result<IdentityTriple, CorrelationGap>) -> Self {
        match result {
            Ok(triple) => Self::Correlated(triple),
            Err(CorrelationGap::NoSession) => Self::NoSession,
            Err(gap) => Self::Failed(gap),
        }
    }

    /// The triple to write, if correlation held.
    #[must_use]
    pub fn triple(&self) -> Option<&IdentityTriple> {
        match self {
            Self::Correlated(triple) => Some(triple),
            Self::Changed | Self::Failed(_) | Self::NoSession => None,
        }
    }

    /// Named failed leg, or `None` when correlated OR when no session identity
    /// existed to correlate. Writers must report this.
    #[must_use]
    pub fn name(&self) -> Option<&'static str> {
        match self {
            Self::Correlated(_) | Self::NoSession => None,
            Self::Changed => Some("session identity changed"),
            Self::Failed(gap) => Some(gap.name()),
        }
    }
}

/// Keep correlated facts only when the same triple is proved on both sides of
/// a durable cut. A change, or a gap on either side, writes no correlated event.
/// When NEITHER side had a session identity there was no question to answer:
/// the outcome is [`CorrelationOutcome::NoSession`], and no gap is named. One
/// side absent while the other proved an identity is still a failed correlation.
#[must_use]
pub fn retain_correlation(
    before: &Result<IdentityTriple, CorrelationGap>,
    after: &Result<IdentityTriple, CorrelationGap>,
) -> CorrelationOutcome {
    match (before, after) {
        (Ok(left), Ok(right)) if left.same_incarnation(right) => {
            CorrelationOutcome::Correlated(left.clone())
        }
        (Ok(_), Ok(_)) => CorrelationOutcome::Changed,
        (Err(CorrelationGap::NoSession), Err(CorrelationGap::NoSession)) => {
            CorrelationOutcome::NoSession
        }
        // A named gap on EITHER side outranks a NoSession on the other: the
        // real failed leg must never be masked by the "no question" variant.
        // Or-alternatives are tried in order, so with two named gaps the
        // after side still names the leg; a failing guard falls through to
        // the next alternative before the next arm.
        (_, Err(gap)) | (Err(gap), _) if *gap != CorrelationGap::NoSession => {
            CorrelationOutcome::Failed(*gap)
        }
        // One side proved an identity and the other found none: a one-sided
        // absence is still a failed correlation, named for the absent side.
        // Both sides NoSession above is the ONLY route to `NoSession`.
        (_, Err(gap)) | (Err(gap), _) => CorrelationOutcome::Failed(*gap),
    }
}

/// (a) Checkpoint integrity: is this record from the incarnation that is here
/// NOW? Compactseats' question. Do not pass the opening target triple here.
#[must_use]
pub fn caller_matches_live(caller: &IdentityTriple, live: &IdentityTriple) -> bool {
    caller.same_incarnation(live)
}

/// (b) Request-routing integrity: is the responder the incarnation this
/// request was opened against? The waiter's question. Do not pass live
/// session identity here.
#[must_use]
pub fn caller_matches_recorded_target(caller: &IdentityTriple, recorded: &IdentityTriple) -> bool {
    caller.same_incarnation(recorded)
}

/// Build the triple from ONE viewer observation. The server fact is the
/// format's `#{socket_path}` field — never the selector used to address tmux.
///
/// # Errors
///
/// [`CorrelationGap`] naming which leg failed.
pub fn triple_from_viewer(
    observed: &crate::tmux::ObservedViewer,
    pane: &str,
    meta_dir: &Path,
) -> Result<IdentityTriple, CorrelationGap> {
    let Some(server) = observed
        .socket_path
        .as_deref()
        .filter(|path| !path.is_empty())
    else {
        return Err(CorrelationGap::Unreadable);
    };
    if pane.is_empty() {
        return Err(CorrelationGap::Unreadable);
    }
    let session_uuid = correlate_uuid_in(&observed.session_uuid, meta_dir)?;
    Ok(IdentityTriple {
        server: server.to_owned(),
        pane: pane.to_owned(),
        session_uuid,
    })
}

/// Correlate a pane-keyed uuid reading with the classified `meta` node.
pub(crate) fn correlate_uuid_in(
    option: &crate::tmux::OptionReading,
    meta_dir: &Path,
) -> Result<String, CorrelationGap> {
    match crate::store::read_source(&crate::store::open(meta_dir).meta_path()) {
        crate::store::SourceRead::Absent => Err(CorrelationGap::MetaMissing),
        crate::store::SourceRead::Invalid(_) => Err(CorrelationGap::MetaNonregular),
        crate::store::SourceRead::Unreadable(_) => Err(CorrelationGap::MetaUnreadable),
        crate::store::SourceRead::Ready(bytes) => correlate_uuid(option, &bytes),
    }
}

/// Observe one pane on one server and correlate its uuid with `meta_dir`.
///
/// ONE pane-keyed tmux query (viewer fields + uuid + `socket_path`). A failed
/// query is unreadable, never vacant.
///
/// # Errors
///
/// [`CorrelationGap`] naming which leg failed.
pub fn observe_triple(
    server: &ServerId,
    pane: &str,
    meta_dir: &Path,
) -> Result<IdentityTriple, CorrelationGap> {
    #[cfg(test)]
    if let Some(hit) = take_observe() {
        return hit;
    }
    let Some(observed) = transport::observe_viewer(server, pane) else {
        return Err(CorrelationGap::Unreadable);
    };
    triple_from_viewer(&observed, pane, meta_dir)
}

/// Observe the calling pane on the caller's server against the helper directory.
///
/// # Errors
///
/// [`CorrelationGap`] naming which leg failed.
pub fn observe_caller(dir: &Path) -> Result<IdentityTriple, CorrelationGap> {
    #[cfg(test)]
    if let Some(hit) = take_observe() {
        return hit;
    }
    let (pane, server) = classify_caller(
        crate::doors::calling_pane_id(),
        crate::doors::caller_server_reading(),
    )?;
    observe_triple(&server, &pane, dir)
}

/// The caller's two markers decide whether a session context exists at all.
///
/// [`CorrelationGap::NoSession`] requires BOTH markers POSITIVELY absent: no
/// `TMUX_PANE` and no `TMUX`. A partial pair (`TMUX` without `TMUX_PANE`, or
/// the reverse) and a malformed `TMUX` that names no absolute socket are
/// FAILED observations and keep their named leg — a failed observation is
/// never treated as absence.
fn classify_caller(
    pane: Option<String>,
    server: crate::doors::CallerServer,
) -> Result<(String, ServerId), CorrelationGap> {
    use crate::doors::CallerServer as Reading;
    match (pane, server) {
        (None, Reading::Absent) => Err(CorrelationGap::NoSession),
        (Some(pane), Reading::Resolved(server)) => Ok((pane, server)),
        _ => Err(CorrelationGap::Unreadable),
    }
}

#[cfg(test)]
thread_local! {
    static NEXT_OBSERVE: std::cell::RefCell<Vec<Result<IdentityTriple, CorrelationGap>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn queue_observe(result: Result<IdentityTriple, CorrelationGap>) {
    NEXT_OBSERVE.with(|queue| queue.borrow_mut().push(result));
}

#[cfg(test)]
fn take_observe() -> Option<Result<IdentityTriple, CorrelationGap>> {
    NEXT_OBSERVE.with(|queue| {
        let mut queue = queue.borrow_mut();
        (!queue.is_empty()).then(|| queue.remove(0))
    })
}

#[cfg(test)]
pub(crate) fn clear_observe() {
    NEXT_OBSERVE.with(|queue| queue.borrow_mut().clear());
}

#[cfg(test)]
thread_local! {
    static TEST_RESOLVE: std::cell::RefCell<Option<(Resolved, ServerId)>> =
        const { std::cell::RefCell::new(None) };
    static TEST_DELIVER: std::cell::RefCell<
        Option<Result<crate::deliver::Delivered, crate::deliver::Failure>>,
    > = const { std::cell::RefCell::new(None) };
    static DURING_DELIVERY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static TEST_SAID: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static TEST_BODY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static AFTER_RESOLVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The composed body of the last injected delivery, taken once: what a real one frames and stores.
#[cfg(test)]
pub(crate) fn take_test_body() -> Option<String> {
    TEST_BODY.with(|slot| slot.borrow_mut().take())
}

#[cfg(test)]
pub(crate) fn fixture_address(slot: &str, agent: &str) {
    set_test_address_observation(
        crate::tmux::ObservedViewer {
            slot: Some(slot.into()),
            session: Some("s".into()),
            agent: Some(agent.into()),
            ..crate::tmux::ObservedViewer::default()
        },
        crate::tmux::SessionIdentity {
            id: "$0".into(),
            created: "1".into(),
        },
    );
}

/// What happens to the world while the injected delivery is in flight.
#[cfg(test)]
pub(crate) fn set_during_delivery(act: impl FnOnce() + 'static) {
    DURING_DELIVERY.with(|slot| *slot.borrow_mut() = Some(Box::new(act)));
}

/// What happens to the world as the injected resolution returns, once.
#[cfg(test)]
pub(crate) fn set_after_resolve(act: impl FnOnce() + 'static) {
    AFTER_RESOLVE.with(|slot| *slot.borrow_mut() = Some(Box::new(act)));
}

/// What the injected delivery writes to its error stream, as a real one does.
#[cfg(test)]
pub(crate) fn set_test_delivery_said(said: &str) {
    TEST_SAID.with(|slot| *slot.borrow_mut() = said.as_bytes().to_vec());
}

#[cfg(test)]
pub(crate) fn set_test_resolve(resolved: Resolved, server: ServerId) {
    TEST_RESOLVE.with(|slot| *slot.borrow_mut() = Some((resolved, server)));
}

#[cfg(test)]
pub(crate) fn set_test_delivery(
    result: Result<crate::deliver::Delivered, crate::deliver::Failure>,
) {
    TEST_DELIVER.with(|slot| *slot.borrow_mut() = Some(result));
}

#[cfg(test)]
thread_local! {
    static TEST_ADDRESS: std::cell::RefCell<
        Option<(crate::tmux::ObservedViewer, crate::tmux::SessionIdentity)>,
    > = const { std::cell::RefCell::new(None) };
}

/// Inject only tmux's two answers about the target pane; the seat policy stays real.
#[cfg(test)]
pub(crate) fn set_test_address_observation(
    viewer: crate::tmux::ObservedViewer,
    physical: crate::tmux::SessionIdentity,
) {
    TEST_ADDRESS.with(|slot| *slot.borrow_mut() = Some((viewer, physical)));
}

/// The target pane's stamps and its physical session, as tmux answers now.
fn address_observation(
    server: &ServerId,
    pane: &str,
) -> (
    Option<crate::tmux::ObservedViewer>,
    Option<crate::tmux::SessionIdentity>,
) {
    #[cfg(test)]
    if let Some((viewer, physical)) = TEST_ADDRESS.with(|slot| slot.borrow().clone()) {
        return (Some(viewer), Some(physical));
    }
    (
        transport::reask_viewer(server, pane),
        transport::reask_pane_session_identity(server, pane),
    )
}

#[cfg(test)]
fn take_test_resolve() -> Option<(Resolved, ServerId)> {
    let hit = TEST_RESOLVE.with(|slot| slot.borrow_mut().take());
    if hit.is_some()
        && let Some(act) = AFTER_RESOLVE.with(|slot| slot.borrow_mut().take())
    {
        act();
    }
    hit
}

#[cfg(test)]
fn take_test_delivery() -> Option<Result<crate::deliver::Delivered, crate::deliver::Failure>> {
    TEST_DELIVER.with(|slot| slot.borrow_mut().take())
}

#[cfg(test)]
pub(crate) fn clear_test_hooks() {
    clear_observe();
    TEST_RESOLVE.with(|slot| *slot.borrow_mut() = None);
    TEST_DELIVER.with(|slot| *slot.borrow_mut() = None);
    DURING_DELIVERY.with(|slot| *slot.borrow_mut() = None);
    AFTER_RESOLVE.with(|slot| *slot.borrow_mut() = None);
    TEST_SAID.with(|slot| slot.borrow_mut().clear());
    TEST_BODY.with(|slot| *slot.borrow_mut() = None);
    TEST_ADDRESS.with(|slot| *slot.borrow_mut() = None);
}

/// Delivery used by ask/review/reply so tests can inject a completed paste.
pub(crate) fn deliver_request(
    request: &crate::deliver::Request<'_>,
    err: &mut impl Write,
) -> io::Result<Result<crate::deliver::Delivered, crate::deliver::Failure>> {
    deliver_request_with(request, None, Pins::default(), Ok(None), None, None, err)
        .map(|(delivery, _)| delivery)
}

/// [`deliver_request`], audited for the proved orchestrator seat when `seat`
/// is given, and narrowed to the seat `expect` names, or to the seat `queued`
/// bound ([`deliver_expected`]). The flag says that seat itself refused. A
/// tracked opening's `fence` keeps the target lock the delivery takes.
fn deliver_request_with(
    request: &crate::deliver::Request<'_>,
    seat: Option<&mut Dispatch>,
    pins: Pins<'_>,
    expect: Expectation<'_>,
    queued: Option<Pinned<'_>>,
    fence: Option<&Fence>,
    err: &mut impl Write,
) -> io::Result<(
    Result<crate::deliver::Delivered, crate::deliver::Failure>,
    bool,
)> {
    #[cfg(test)]
    if let Some(hit) = take_test_delivery() {
        TEST_BODY.with(|slot| *slot.borrow_mut() = Some(request.body.to_owned()));
        if let Some(act) = DURING_DELIVERY.with(|slot| slot.borrow_mut().take()) {
            act();
        }
        err.write_all(&TEST_SAID.with(std::cell::RefCell::take))?;
        return Ok((hit, false));
    }
    let target = Resolved {
        pane: request.pane.to_owned(),
        agent: request.logged_target.to_owned(),
        slot: request.pane_slot.to_owned(),
        session: request.target_session.to_owned(),
    };
    deliver_expected(request, &target, (expect, queued), seat, pins, fence, err)
}

/// A caller's own proof of the resolved target on the resolved server, asked
/// under the target's send-lock at every check of the guard, so before the
/// first key and before the Enter. An error refuses and names why.
pub(crate) type Exact<'a> = &'a dyn Fn(&ServerId, &Resolved) -> Result<(), String>;

/// What narrows a delivery besides the expected seat.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pins<'a> {
    pub(crate) role: Option<RolePin<'a>>,
    pub(crate) exact: Option<Exact<'a>>,
}

/// A helper's private expected seat (#218 P1): its slot and exact launch token, `""`
/// being a positively absent (legacy) launch. `Err` is a supplied expectation that
/// cannot be used; it refuses before input and never falls back to no expectation.
pub(crate) type Expectation<'a> = Result<Option<(&'a str, &'a str)>, &'static str>;

/// A confirmed redirect carries the target's exact role, server and incarnation.
#[derive(Clone, Copy)]
pub(crate) struct RolePin<'a> {
    pub(crate) name: &'a str,
    pub(crate) root: &'a Path,
    pub(crate) server: &'a ServerId,
    pub(crate) uuid: &'a str,
}

impl RolePin<'_> {
    fn changed(
        self,
        server: &ServerId,
        target: &Resolved,
        correlated: Option<&str>,
        bytes: &[u8],
    ) -> bool {
        server != self.server
            || target.session != self.name
            || target.slot != "main"
            || correlated != Some(self.uuid)
            || !meta::is_seat(bytes, self.root)
    }
}

/// One guarded delivery to `target`, narrowed by a `send` helper's expected
/// seat or a console redirect's proved role. The flag says the expected seat
/// itself refused (malformed, or its comparison failed at admission or
/// re-proof), so the refusal is no attempt of the action it carried. For
/// the proved orchestrator seat, once the guard admitted the target and
/// before any input, `seat` writes its request row naming the uuid the guard
/// proved. A row that cannot be written refuses before input. With `queued`,
/// the bound seat replaces `expect` and its physical tmux session is pinned in
/// the guard, which makes the delivery a queued one ([`AddressGuard::queued`]).
/// A `fence` keeps the target lock the delivery takes ([`AddressGuard::fenced`]).
pub(crate) fn deliver_expected(
    request: &crate::deliver::Request<'_>,
    target: &Resolved,
    (expect, queued): (Expectation<'_>, Option<Pinned<'_>>),
    seat: Option<&mut Dispatch>,
    Pins { role, exact }: Pins<'_>,
    fence: Option<&Fence>,
    err: &mut impl Write,
) -> io::Result<(
    Result<crate::deliver::Delivered, crate::deliver::Failure>,
    bool,
)> {
    let mode = address_mode(request.actor);
    // The watchdog journals a routed delivery-abandoned row for a proven
    // pre-input refusal. Keep its diagnostics on stderr without also appending
    // a generic refusal on every retry. A later stage always gets its audit.
    let owed = request.actor == crate::watchdog::WATCHDOG_ACTOR
        && !request.reference.is_empty()
        && crate::watchdog::owed_notice(request.action);
    let mut refuse = |reason: &Refusal| {
        report_refusal(
            request.dir,
            request.actor,
            reason,
            Stage::BeforeInput,
            owed,
            err,
        )
    };
    // The expectation only narrows admission: it never selects the mode, so Role,
    // cross-session and caller proof are exactly those of the same request without it.
    let want = match expect {
        _ if queued.is_some() => queued.as_ref().map(|pinned| pinned.bound.seat()),
        Ok(None) => None,
        Ok(Some((slot, launch))) if is_slot(slot) => Some(Seat {
            slot: slot.to_owned(),
            name: target.agent.clone(),
            launch: launch.to_owned(),
        }),
        unusable => {
            let why = unusable.err().unwrap_or("its expected slot is malformed");
            let reason = Refusal::Seat(format!(
                "seat {} ({}) could not be proven: {why}",
                target.agent, target.slot
            ));
            refuse(&reason)?;
            return Ok((Err(crate::deliver::refused("", Stage::BeforeInput)), true));
        }
    };
    // A refused admission, and an admitted one whose audit request row the
    // seat cannot write, end in the same before-input refusal; `lost` says
    // whether the expected seat is gone.
    let lost = match admit_pinned(
        request.dir,
        request.server,
        target,
        mode,
        None,
        (want.as_ref(), role),
        queued.as_ref().map(|pinned| &pinned.bound.session),
    ) {
        Ok(guard) => {
            let attended = queued.as_ref().is_some_and(|pinned| pinned.attended);
            // A waiting line the queue chose to steer carries its steering;
            // every other delivery is the ordinary one.
            let steering = queued.and_then(|pinned| pinned.steering);
            let mut guard = guard
                .acting(request.actor)
                .attended(attended)
                .exactly(exact)
                .steered(steering)
                .fenced(fence);
            guard.owed = owed;
            if let Some(seat) = seat
                && let Err(why) = seat.request_admitted(&guard)
            {
                seat.refuse(&why, err)?;
                false
            } else {
                let delivery = crate::deliver::deliver_checked(request, Some(&guard), false, err)?;
                return Ok((delivery, guard.expected_lost.get()));
            }
        }
        Err(why) => {
            refuse(&why)?;
            matches!(why, Refusal::Expected(_))
        }
    };
    Ok((Err(crate::deliver::refused("", Stage::BeforeInput)), lost))
}

/// Observe, run `cut`, re-observe. Correlation is kept only when the triple is
/// unchanged across the cut.
fn across_cut<T>(
    server: &ServerId,
    pane: &str,
    meta_dir: &Path,
    cut: impl FnOnce() -> T,
) -> (T, CorrelationOutcome) {
    across_cut_with(|| observe_triple(server, pane, meta_dir), cut)
}

/// The testable cut: inject the observation.
pub(crate) fn across_cut_with<T>(
    mut observe: impl FnMut() -> Result<IdentityTriple, CorrelationGap>,
    cut: impl FnOnce() -> T,
) -> (T, CorrelationOutcome) {
    let before = observe();
    let value = cut();
    let after = observe();
    (value, retain_correlation(&before, &after))
}

/// Observe the caller, run `cut`, re-observe.
pub(crate) fn caller_across_cut<T>(dir: &Path, cut: impl FnOnce() -> T) -> (T, CorrelationOutcome) {
    across_cut_with(|| observe_caller(dir), cut)
}

/// Observe a named participant before consulting any routing data there.
pub(crate) fn pin_participant(dir: &Path, session: &str, own: &str) {
    if let Ok(path) = participant_dir(dir, session) {
        if session == own {
            store::binding::include_local(dir, &path);
        } else {
            store::binding::include(&path);
        }
    }
}

/// A named lookup already addresses a directory before the roster read.
/// A raw pane names its participant only as the resolution returns.
pub(crate) fn pin_route(dir: &Path, caller: &str, own: &str, target: &str) {
    pin_participant(dir, caller, own);
    if let Ok(Lookup::Named { session, .. }) = lookup(target, own) {
        pin_participant(dir, &session, own);
    }
}

/// Meta directory for an admitted target session.
fn target_meta_dir(dir: &Path, resolved_session: &str, own_session: &str) -> PathBuf {
    if resolved_session.is_empty() || resolved_session == own_session {
        dir.to_path_buf()
    } else {
        dir.parent()
            .map_or_else(|| dir.to_path_buf(), |root| root.join(resolved_session))
    }
}

/// Canonical state wins; fallback is permitted only on positive absence.
/// Existing no-follow directory/file doors keep damage from selecting a copy.
pub(crate) fn address_meta(dir: &Path, session: &str) -> Result<(PathBuf, Vec<u8>), String> {
    let fallback = participant_dir(dir, session).map_err(|e| e.to_string())?;
    let root = crate::doors::state_root(crate::shape::current()).ok_or("state root unavailable")?;
    let canonical = root.join("sessions").join(session);
    let read = |path: &Path| store::read_capped_in(path, store::META, u64::MAX);
    let (path, source) = match read(&canonical) {
        Ok(store::SourceRead::Absent) => (fallback.clone(), read(&fallback)),
        source => (canonical, source),
    };
    match source {
        Ok(store::SourceRead::Ready(bytes)) => Ok((path, bytes)),
        Ok(store::SourceRead::Absent) => Ok((path, Vec::new())),
        _ => Err(
            "session meta unreadable or damaged; orchestrator role cannot be ruled out".to_owned(),
        ),
    }
}

/// Typed entry authority; helper environment and display actors cannot mint Owner.
#[derive(Clone)]
pub(crate) enum AddressMode<'a> {
    Initiate,
    Reply(&'a str),
    Owner,
    /// ae's own leg, bound to the slot and launch it captured: only the seat proof applies.
    Leg(&'a str, &'a str),
}

// lib::speaks_as_reserved rejects helper overrides in both console:/human:
// namespaces; only the typed console submit path may mint these identities.
fn address_mode(actor: &str) -> AddressMode<'static> {
    if matches!(actor, CONSOLE_SINK | CONSOLE_DISPLAY) {
        AddressMode::Owner
    } else {
        AddressMode::Initiate
    }
}

/// Physical caller proof shared by entry, bound replies and refusal auditing.
pub(crate) fn proven_caller(
    dir: &Path,
) -> Result<(crate::tmux::ObservedViewer, ServerId, PathBuf, String), String> {
    let (viewer, server) = crate::actual_calling_pane().ok_or("caller pane unproven")?;
    let (caller_dir, bytes) =
        crate::relay::physical_session(dir, &viewer, &server).map_err(str::to_owned)?;
    let uuid = correlate_uuid(&viewer.session_uuid, &bytes).map_err(|_| "caller UUID unproven")?;
    Ok((viewer, server, caller_dir, uuid))
}

/// Why an address was refused: a role's keeps O2's owner routes, a seat's is ordinary.
#[derive(Debug, Clone)]
pub(crate) enum Refusal {
    Role(String),
    Seat(String),
    /// A helper's expected seat itself refused (#218 P1): shown and audited as the
    /// inner refusal; the origin only tells the helper it was no carried attempt.
    Expected(Box<Self>),
}

impl<T: AsRef<str> + ?Sized> From<&T> for Refusal {
    fn from(reason: &T) -> Self {
        Self::Role(reason.as_ref().to_owned())
    }
}

impl From<&Refusal> for Refusal {
    fn from(reason: &Refusal) -> Self {
        reason.clone()
    }
}

impl Refusal {
    /// The refusal's own words, an expected seat's as shown.
    fn reason(&self) -> &str {
        match self {
            Self::Role(reason) | Self::Seat(reason) => reason,
            Self::Expected(shown) => shown.reason(),
        }
    }
}

/// The current seat a stamped pane holds; an empty `launch` is a legacy row (Q1a).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seat {
    slot: String,
    name: String,
    launch: String,
}

impl Seat {
    /// Names the seat an address was BOUND to, never its successor.
    fn label(&self) -> String {
        let Self { slot, name, launch } = self;
        let launch = Some(launch.as_str()).filter(|l| !l.is_empty());
        format!(
            "seat {name} ({slot}, launch {})",
            launch.unwrap_or("legacy")
        )
    }

    fn replaced(&self) -> Refusal {
        Refusal::Seat(format!("{} was replaced", self.label()))
    }
}

/// The seat a pane claims, proven CURRENT from one meta snapshot; `None` is an observed
/// raw pane (Q2a). A gap or duplicate is unproven; a refusal names `bound`.
fn current_seat(
    bytes: &[u8],
    target: &Resolved,
    (viewer, physical): (Option<&crate::tmux::ObservedViewer>, bool),
    expected: Option<&Seat>,
    bound: Option<&Seat>,
) -> Result<Option<Seat>, Refusal> {
    let stamped = viewer.and_then(|v| v.slot.as_deref()).unwrap_or_default();
    let name = viewer.and_then(|v| v.agent.as_deref()).unwrap_or_default();
    let slot = Some(stamped)
        .filter(|s| !s.is_empty())
        .unwrap_or(&target.slot);
    if slot.is_empty() && expected.is_none() {
        // A raw pane binds its OBSERVED physical session, never absence.
        return match (viewer, physical) {
            (Some(_), true) => Ok(None),
            _ => Err(Refusal::Seat(format!(
                "target pane {} could not be proven: it or its physical tmux session is unreadable",
                target.pane
            ))),
        };
    }
    let shown = Some(name)
        .filter(|n| !n.is_empty())
        .unwrap_or(&target.agent);
    let who = bound.map_or_else(|| format!("seat {shown} ({slot})"), Seat::label);
    let says = |what: &str| Refusal::Seat(format!("{who} {what}"));
    let unproven = |why: &str| says(&format!("could not be proven: {why}"));
    let row = |key: &str| {
        (
            meta::sole_value(bytes, key),
            meta::first_value(bytes, key).is_some(),
        )
    };
    if viewer.is_none() || name.is_empty() || !is_slot(stamped) {
        return Err(unproven("its pane stamps are unreadable or incomplete"));
    }
    if !target.slot.is_empty() && target.slot != stamped {
        return Err(unproven("its pane stamp names another slot"));
    }
    if !physical {
        return Err(unproven("its physical tmux session is unreadable"));
    }
    if bytes.is_empty() {
        return Err(says("is retired: its session record is gone"));
    }
    if row("session_id") == (None, true) {
        return Err(unproven("duplicate session_id rows"));
    }
    match row(&format!("seat.{slot}")) {
        (None, false) => return Err(says("is retired: its roster row is gone")),
        (None, true) => return Err(unproven("duplicate seat rows")),
        (Some(holder), _) if holder != name.as_bytes() => return Err(says("was replaced")),
        _ => {}
    }
    let launch = match launch_row(bytes, slot) {
        LaunchRow::Legacy => "",
        LaunchRow::Token(token) => token,
        LaunchRow::Damaged(why) => return Err(unproven(why)),
    };
    Ok(Some(Seat {
        slot: slot.to_owned(),
        name: name.to_owned(),
        launch: launch.to_owned(),
    }))
}

/// One snapshot's `launch_id.<slot>` row, as the seat proof reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchRow<'a> {
    /// Positively absent: a legacy seat with no launch token.
    Legacy,
    /// Exactly one nonempty UTF-8 token.
    Token(&'a str),
    /// Empty, duplicate or non-UTF-8: no incarnation can be proven.
    Damaged(&'static str),
}

/// THE reader of a seat's incarnation row, for the 2b proof and for every
/// snapshot a later delivery must match (#218 2c).
pub(crate) fn launch_row<'a>(bytes: &'a [u8], slot: &str) -> LaunchRow<'a> {
    let key = format!("launch_id.{slot}");
    match (
        meta::sole_value(bytes, &key),
        meta::first_value(bytes, &key).is_some(),
    ) {
        (None, false) => LaunchRow::Legacy,
        (Some(token), _) if !token.is_empty() => std::str::from_utf8(token)
            .map_or(LaunchRow::Damaged("damaged launch row"), LaunchRow::Token),
        _ => LaunchRow::Damaged("damaged or duplicate launch rows"),
    }
}

/// The `send` helper's private expected-seat members for the seat at `slot` whose
/// incarnation row a decision read as `row` (#218 2c): a token, or `LEGACY=1` for a
/// positively absent row. `Err` is a damaged row: the caller refuses, never sends.
pub(crate) fn expected_members<'a>(
    slot: &'a str,
    row: LaunchRow<'a>,
) -> Result<[(&'static str, &'a str); 2], &'static str> {
    match row {
        LaunchRow::Token(token) => Ok([("_AE_EXPECT_SLOT", slot), ("_AE_EXPECT_LAUNCH", token)]),
        LaunchRow::Legacy => Ok([("_AE_EXPECT_SLOT", slot), ("_AE_EXPECT_LEGACY", "1")]),
        LaunchRow::Damaged(why) => Err(why),
    }
}

/// Refuse, before anything is typed, a delivery whose deciding snapshot could not
/// prove the seat's incarnation: one `refused` record as `actor`, one line.
pub(crate) fn refuse_unproven_seat(
    dir: &Path,
    actor: &str,
    (agent, slot): (&str, &str),
    why: &str,
    err: &mut impl Write,
) -> io::Result<()> {
    let reason = Refusal::Seat(format!("seat {agent} ({slot}) could not be proven: {why}"));
    refuse_as(dir, actor, &reason, Stage::BeforeInput, err)
}

/// A snapshot's `session_id` AS WRITTEN: the one row's raw bytes, and whether any row exists.
type SessionIdRow = (Option<Vec<u8>>, bool);

/// Reusable under-lock proof. An aborted guard never becomes live again.
pub(crate) struct AddressGuard<'a> {
    dir: &'a Path,
    server: &'a ServerId,
    target: Resolved,
    mode: AddressMode<'a>,
    actor: &'a str,
    owed: bool,
    stamp: (
        Option<crate::tmux::SessionIdentity>,
        SessionIdRow,
        Option<Seat>,
        meta::MetaAgentRole,
    ),
    /// A helper's expected seat, re-proven at every check; never a mode or privilege.
    expected: Option<Seat>,
    /// A queued ask's bound tmux session, re-proven at every check with
    /// [`Self::expected`]'s name.
    expected_physical: Option<crate::tmux::SessionIdentity>,
    /// The bound seat is a direct line's: proven as pinned, delivered attended.
    attended: bool,
    role: Option<RolePin<'a>>,
    exact: Option<Exact<'a>>,
    /// Whether a check refused because that expected seat itself no longer held.
    expected_lost: std::cell::Cell<bool>,
    aborted: std::cell::Cell<bool>,
    /// Whether the delivery was let through to an Enter on its own paste.
    pub(crate) pressed: std::cell::Cell<bool>,
    /// The canonical uuid the pane's live session and the record's one
    /// `session_id` row both name in this snapshot, or `None` when they do
    /// not agree.
    correlated: Option<String>,
    /// Whether an audited delivery bound its row to [`Self::correlated`]:
    /// every later check then requires the same agreement.
    audited: std::cell::Cell<bool>,
    /// The steer a queued delivery under this guard makes, taken once
    /// ([`Self::steering`]).
    steering: std::cell::RefCell<Option<Steering<'a>>>,
    /// The slot a tracked opening keeps the target lock in, from its
    /// delivery's acquisition through its publication ([`Self::fenced`]).
    fence: Option<&'a Fence>,
}

/// Where a tracked opening keeps the target lock its delivery took, until
/// both journal appends of its publication are done; dropping it releases
/// the lock.
pub(crate) type Fence = std::cell::Cell<Option<std::fs::File>>;

/// The ONE role-session entry policy. Ordinary targets preserve compatibility;
/// role membership is physical server + tmux session identity, UUID cross-check only.
pub(crate) fn admit_agent_address<'a>(
    dir: &'a Path,
    server: &'a ServerId,
    target: &Resolved,
    mode: AddressMode<'a>,
) -> Result<AddressGuard<'a>, Refusal> {
    admit(dir, server, target, mode, None, (None, None))
}

/// [`admit_agent_address`] naming `bound`, the seat a guard or a leg bound, in refusals.
/// `want` is a helper's expected seat: it adds a refusal and changes nothing else.
fn admit<'a>(
    dir: &'a Path,
    server: &'a ServerId,
    target: &Resolved,
    mode: AddressMode<'a>,
    bound: Option<&Seat>,
    wants: (Option<&Seat>, Option<RolePin<'a>>),
) -> Result<AddressGuard<'a>, Refusal> {
    admit_pinned(dir, server, target, mode, bound, wants, None)
}

/// [`admit`] for a queued ask: `physical` is the tmux session its Send bound
/// the pane to, and the expected seat's name must still match too. Every
/// re-proof of the guard compares both again.
fn admit_pinned<'a>(
    dir: &'a Path,
    server: &'a ServerId,
    target: &Resolved,
    mode: AddressMode<'a>,
    bound: Option<&Seat>,
    wants: (Option<&Seat>, Option<RolePin<'a>>),
    physical: Option<&crate::tmux::SessionIdentity>,
) -> Result<AddressGuard<'a>, Refusal> {
    let mut induced = false;
    let admitted = admit_proving(
        dir,
        server,
        target,
        mode,
        bound,
        wants,
        physical,
        &mut induced,
    );
    // Once the snapshot shows the expected seat itself refused, every later exit keeps
    // that origin, the Role checks' included, in their own order and words (#218 F3).
    admitted.map_err(|refusal| {
        if induced {
            Refusal::Expected(Box::new(refusal))
        } else {
            refusal
        }
    })
}

/// The expected seat's refusal, from ONE snapshot's proven `seat`: another
/// slot or launch. A queued ask's seat (`bound` given in `pinned`) is also
/// lost to another name, or to another tmux session than the one observed.
fn expected_lost(
    seat: &Result<Option<Seat>, Refusal>,
    expected: Option<&Seat>,
    (observed, bound): (
        Option<&crate::tmux::SessionIdentity>,
        Option<&crate::tmux::SessionIdentity>,
    ),
    target: &Resolved,
) -> Option<Refusal> {
    match (seat, expected) {
        (Ok(Some(now)), Some(want)) if (&want.slot, &want.launch) != (&now.slot, &now.launch) => {
            return Some(want.replaced());
        }
        (Ok(Some(now)), Some(want)) if bound.is_some() && want.name != now.name => {
            return Some(Refusal::Seat(format!(
                "seat {} ({}) could not be proven: its name changed to {} since the message was queued",
                want.name, want.slot, now.name
            )));
        }
        _ => {}
    }
    // Only a seat this snapshot proved is compared: an unproven one keeps its
    // own refusal.
    bound
        .filter(|bound| seat.is_ok() && observed != Some(*bound))
        .map(|_| {
            let who = expected.map_or_else(
                || format!("target pane {}", target.pane),
                |want| format!("seat {} ({})", want.name, want.slot),
            );
            Refusal::Seat(format!(
                "{who} could not be proven: its tmux session changed since the message was queued"
            ))
        })
}

/// [`admit`]'s proof from ONE snapshot; it sets `induced` once that snapshot shows a
/// helper's expected seat refusing what the same facts admit without it.
#[expect(
    clippy::too_many_arguments,
    reason = "one snapshot's target, its expectations and the induced flag, spelled out"
)]
fn admit_proving<'a>(
    dir: &'a Path,
    server: &'a ServerId,
    target: &Resolved,
    mode: AddressMode<'a>,
    bound: Option<&Seat>,
    (want, role_pin): (Option<&Seat>, Option<RolePin<'a>>),
    physical_want: Option<&crate::tmux::SessionIdentity>,
    induced: &mut bool,
) -> Result<AddressGuard<'a>, Refusal> {
    let (_, bytes) = address_meta(dir, &target.session).map_err(Refusal::Role)?;
    let role = meta::meta_agent_role(&bytes);
    let (viewer, physical) = address_observation(server, &target.pane);
    let expected = match mode {
        AddressMode::Leg(slot, launch) => Some(Seat {
            slot: slot.to_owned(),
            name: target.agent.clone(),
            launch: launch.to_owned(),
        }),
        _ => want.cloned(),
    };
    let observed = (viewer.as_ref(), physical.is_some());
    let named = bound.or(expected.as_ref());
    let wrap = |refusal: Refusal| match refusal {
        Refusal::Seat(why) if role != meta::MetaAgentRole::Absent => Refusal::Role(why),
        refusal => refusal,
    };
    let seat = current_seat(&bytes, target, observed, expected.as_ref(), named);
    // The expected seat's own comparison, last as it always was; a leg's stays ordinary.
    let pinned = (physical.as_ref(), physical_want);
    let lost = expected_lost(&seat, expected.as_ref(), pinned, target);
    let compared = lost.map_or(seat, Err);
    // A helper's expectation refused what the same facts admit without it (a mismatch,
    // or a positively observed raw pane); `admit` carries that origin past this point.
    *induced = want.is_some()
        && !matches!(mode, AddressMode::Leg(..))
        && compared.is_err()
        && current_seat(&bytes, target, observed, None, bound).is_ok();
    let seat = compared.map_err(wrap);
    let viewer = viewer.unwrap_or_default();
    let correlated = correlate_uuid(&viewer.session_uuid, &bytes).ok();
    if role_pin.is_some_and(|pin| pin.changed(server, target, correlated.as_deref(), &bytes)) {
        return Err("confirmed orchestrator target changed before delivery".into());
    }
    // The same snapshot's id AS WRITTEN; two rows stamp apart from none.
    let sid = (
        meta::sole_value(&bytes, "session_id").map(<[u8]>::to_vec),
        meta::first_value(&bytes, "session_id").is_some(),
    );
    if role != meta::MetaAgentRole::Absent {
        let parsed = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        let meta::ServerSelector::Positive(selector) = parsed.server_selector() else {
            return Err("orchestrator role server unproven".into());
        };
        if !crate::fleet_read::SocketPaths::live()
            .proven_same(server, &ServerId::Selected(selector))
            || meta::sole_value(&bytes, "session") != Some(target.session.as_bytes())
        {
            return Err("orchestrator role target identity changed".into());
        }
    }

    if role != meta::MetaAgentRole::Absent
        && !matches!(mode, AddressMode::Owner | AddressMode::Leg(..))
    {
        let fail = "orchestrator role refuses unproven/outside initiation; use its pane, ae chat, ae app or Telegram";
        if role == meta::MetaAgentRole::Damaged {
            return Err(fail.into());
        }
        let (_, actual, caller_dir, _) = proven_caller(dir).map_err(|_| fail)?;
        correlate_uuid(&viewer.session_uuid, &bytes).map_err(|_| fail)?;
        let pane = crate::doors::calling_pane_id().ok_or(fail)?;
        if let AddressMode::Reply(id) = mode {
            check_role_request(
                dir,
                id,
                &target.session,
                &crate::own_session(&caller_dir),
                None,
                false,
            )
            .map_err(Refusal::Role)?;
        } else {
            let mut sockets = crate::fleet_read::SocketPaths::live();
            let caller_identity = transport::observe_pane_session_identity(&actual, &pane);
            if !sockets.proven_same(&actual, server)
                || physical.is_none()
                || physical != caller_identity
            {
                return Err(fail.into());
            }
        }
    }
    Ok(AddressGuard {
        dir,
        server,
        target: target.clone(),
        mode,
        actor: "",
        owed: false,
        stamp: (physical, sid, seat?, role),
        expected: want.cloned(),
        expected_physical: physical_want.cloned(),
        attended: false,
        role: role_pin,
        exact: None,
        expected_lost: std::cell::Cell::new(false),
        aborted: std::cell::Cell::new(false),
        pressed: std::cell::Cell::new(false),
        correlated,
        audited: std::cell::Cell::new(false),
        steering: std::cell::RefCell::new(None),
        fence: None,
    })
}

impl<'a> AddressGuard<'a> {
    /// Whether this guard proves a queued ask's bound seat: only a bound seat
    /// pins its tmux session, and only its delivery runs unattended.
    pub(crate) const fn queued(&self) -> bool {
        self.expected_physical.is_some() && !self.attended
    }

    /// Deliver a pinned seat attended: a direct line's one carry keeps every
    /// proof of its bound seat, under [`crate::deliver::Policy::DIRECT`].
    #[must_use]
    pub(crate) const fn attended(mut self, attended: bool) -> Self {
        self.attended = attended;
        self
    }

    /// Ask `exact` too, at every check.
    #[must_use]
    fn exactly(mut self, exact: Option<Exact<'a>>) -> Self {
        self.exact = exact;
        self
    }

    /// Deliver the queued ask this guard proves as the steer `steering`, when
    /// the queue chose one.
    #[must_use]
    pub(crate) fn steered<'s: 'a>(mut self, steering: Option<Steering<'s>>) -> Self {
        self.steering = std::cell::RefCell::new(steering.map(Steering::within));
        self
    }

    /// The steer this guard's delivery makes, handed over once; an attended
    /// delivery never steers.
    pub(crate) fn steering(&self) -> Option<Steering<'a>> {
        if self.queued() {
            self.steering.take()
        } else {
            None
        }
    }

    /// Keep the target lock this guard's delivery takes in `fence`, when
    /// given: a tracked opening then holds it through its publication.
    #[must_use]
    pub(crate) const fn fenced<'f: 'a>(mut self, fence: Option<&'f Fence>) -> Self {
        self.fence = fence;
        self
    }

    /// The target lock this guard's delivery holds until it returns: `held`,
    /// unless the fence takes it at once and keeps it past the return. A fence
    /// serves ONE delivery, the one tracked opening that made it: a second
    /// delivery through it would replace, and so release, the first lock.
    pub(crate) fn keep_lock(&self, held: Option<std::fs::File>) -> Option<std::fs::File> {
        let Some(fence) = self.fence else {
            return held;
        };
        fence.set(held);
        None
    }

    /// Bind an audited delivery to the uuid the pane's live session and its
    /// record agreed on in this guard's snapshot; every later check of this
    /// guard then requires that agreement again.
    ///
    /// # Errors
    ///
    /// Why the snapshot proved no such uuid.
    fn audited_uuid(&self) -> Result<String, &'static str> {
        let uuid = self.correlated.clone().ok_or(
            "the target pane's live session uuid and the one session uuid its record names do not agree",
        )?;
        self.audited.set(true);
        Ok(uuid)
    }

    /// Whether this guard's snapshot correlates the pane's live session and
    /// its record on exactly `uuid`, binding every later check to that
    /// agreement as [`Self::audited_uuid`] does. It reads and narrows only:
    /// no mode, no authority. A `uuid` that is not canonical binds nothing.
    pub(crate) fn bound_to(&self, uuid: &str) -> bool {
        let want = crate::archive::canonical_uuid(uuid);
        !want.is_empty() && self.audited_uuid().is_ok_and(|proved| proved == want)
    }

    /// The actor a refusal is audited as when no caller pane is proven.
    pub(crate) const fn acting(mut self, actor: &'a str) -> Self {
        self.actor = actor;
        self
    }

    /// Re-prove at every first-key/wait boundary; journal exactly one refusal.
    pub(crate) fn check(&self, err: &mut impl Write) -> io::Result<bool> {
        self.check_at(Stage::BeforeInput, err)
    }

    pub(crate) fn check_origin(&self, stage: Stage, err: &mut impl Write) -> io::Result<bool> {
        if let Err(why) = store::binding::check() {
            if !self.aborted.replace(true) {
                writeln!(
                    err,
                    "ae: delivery stopped because {why}, so {}",
                    stage.clause()
                )?;
            }
            return Ok(false);
        }
        Ok(true)
    }

    /// Whether a submit read empty after Enter stands. A queued ask's seat is
    /// re-proven first, since a replacement seat shows an empty box of its own;
    /// any other guard's submit stands as read.
    pub(crate) fn entered(&self, err: &mut impl Write) -> io::Result<bool> {
        if !self.queued() {
            return Ok(true);
        }
        self.check_at(Stage::Entered, err)
    }

    /// [`Self::check`] before a key that follows typed input: `stage` says how far it got.
    pub(crate) fn check_at(&self, stage: Stage, err: &mut impl Write) -> io::Result<bool> {
        if self.aborted.get() {
            return Ok(false);
        }
        let bound = self.stamp.2.as_ref();
        let fresh = admit_pinned(
            self.dir,
            self.server,
            &self.target,
            self.mode.clone(),
            bound,
            (self.expected.as_ref(), self.role),
            self.expected_physical.as_ref(),
        );
        let who = bound.map_or_else(|| format!("target pane {}", self.target.pane), Seat::label);
        let reason = match fresh {
            Ok(now)
                if now.stamp == self.stamp
                    && (!self.audited.get() || now.correlated == self.correlated) =>
            {
                let exact = self.exact.map(|exact| exact(self.server, &self.target));
                let Some(Err(why)) = exact else {
                    return self.check_origin(stage, err);
                };
                let why = Refusal::Seat(format!("{who} could not be proven: {why}"));
                Refusal::Expected(Box::new(why))
            }
            Ok(now) if now.stamp == self.stamp => Refusal::Seat(format!(
                "{who} could not be proven: its live session uuid no longer matches its record"
            )),
            Ok(now)
                if now.stamp.3 != meta::MetaAgentRole::Absent || self.stamp.3 != now.stamp.3 =>
            {
                "role or target seat binding changed during delivery".into()
            }
            Ok(now) => match bound {
                Some(seat) if now.stamp.2.as_ref() != Some(seat) => seat.replaced(),
                _ => Refusal::Seat(format!(
                    "{who} could not be proven: its physical session or session id changed"
                )),
            },
            Err(reason) => reason,
        };
        self.expected_lost
            .set(matches!(reason, Refusal::Expected(_)));
        self.aborted.set(true);
        report_refusal(self.dir, self.actor, &reason, stage, self.owed, err)?;
        Ok(false)
    }
}

pub(crate) fn refuse_address(
    dir: &Path,
    reason: impl Into<Refusal>,
    err: &mut impl Write,
) -> io::Result<()> {
    refuse_as(dir, "", &reason.into(), Stage::BeforeInput, err)
}

/// The ONE refusal line and audit; a seat refusal is audited as its request's `actor`.
pub(crate) fn refuse_as(
    dir: &Path,
    actor: &str,
    why: &Refusal,
    stage: Stage,
    err: &mut impl Write,
) -> io::Result<()> {
    report_refusal(dir, actor, why, stage, false, err)
}

fn report_refusal(
    dir: &Path,
    actor: &str,
    why: &Refusal,
    stage: Stage,
    owed: bool,
    err: &mut impl Write,
) -> io::Result<()> {
    let reason = match why {
        // The origin is the helper's; the line and audit are the refusal shown.
        Refusal::Expected(shown) => return report_refusal(dir, actor, shown, stage, owed, err),
        Refusal::Role(reason) => format!(
            "ae: delivery REFUSED — {reason}; nothing further typed. Report through your own lead; owner routes for an orchestrator role: pane, ae chat, ae app, Telegram."
        ),
        Refusal::Seat(reason) => format!("ae: delivery REFUSED — {reason}; {}.", stage.clause()),
    };
    if owed && stage == Stage::BeforeInput {
        return writeln!(err, "{reason}");
    }
    let helper = matches!(why, Refusal::Seat(_)) && !actor.is_empty();
    let ledger = match proven_caller(dir) {
        Ok((viewer, _, caller_dir, _)) => Some((caller_dir, viewer.agent)),
        Err(_) => helper.then(|| (dir.to_path_buf(), None)),
    };
    if let Some((caller_dir, agent)) = ledger {
        let agent = agent.as_deref().unwrap_or("unknown");
        let line = event_line(&EventFields::new(
            Timestamp::now(),
            if helper { actor } else { agent },
            "refused",
            "",
            "",
            "",
            "",
            "",
            "",
            &reason,
            "",
        ));
        if let Err(why) = store::open(&caller_dir).append_event(&line) {
            writeln!(err, "ae: refusal audit failed: {why}")?;
        }
    }
    writeln!(err, "{reason}")
}

/// Whether a leg a decision handed its seat to may go on (#218 2c): `expect` is
/// that decision's seat, checked against the seat the leg `judged` before the
/// leg's own [`admit_leg`]. A different seat, or an unusable expectation, writes
/// one refusal as `actor` (nothing typed) and answers `false`; `Ok(None)` is `true`.
pub(crate) fn expected_is_judged(
    dir: &Path,
    actor: &str,
    (agent, slot): (&str, &str),
    judged: (&str, &str),
    expect: Expectation<'_>,
    err: &mut impl Write,
) -> io::Result<bool> {
    let refusal = match expect {
        Ok(None) => return Ok(true),
        Ok(Some(want)) if is_slot(want.0) && want == judged => return Ok(true),
        Ok(Some((slot, launch))) if is_slot(slot) => Seat {
            slot: slot.to_owned(),
            name: agent.to_owned(),
            launch: launch.to_owned(),
        }
        .replaced(),
        unusable => {
            let why = unusable.err().unwrap_or("its expected slot is malformed");
            Refusal::Seat(format!("seat {agent} ({slot}) could not be proven: {why}"))
        }
    };
    refuse_as(dir, actor, &refusal, Stage::BeforeInput, err)?;
    Ok(false)
}

/// Admit ae's own leg against the seat it captured: `None` once its refusal is written.
pub(crate) fn admit_leg<'a>(
    request: &crate::deliver::Request<'a>,
    (slot, launch): (&'a str, &'a str),
    err: &mut impl Write,
) -> io::Result<Option<AddressGuard<'a>>> {
    let target = Resolved {
        pane: request.pane.to_owned(),
        agent: request.logged_target.to_owned(),
        slot: request.pane_slot.to_owned(),
        session: request.target_session.to_owned(),
    };
    match admit_agent_address(
        request.dir,
        request.server,
        &target,
        AddressMode::Leg(slot, launch),
    ) {
        Ok(guard) => Ok(Some(guard.acting(request.actor))),
        Err(why) => {
            refuse_as(request.dir, request.actor, &why, Stage::BeforeInput, err).map(|()| None)
        }
    }
}

/// Live binding and the pure fold are shared by reply and both record-only verbs,
/// including idempotent mirror repair. Legacy ordinary requests never enter here.
pub(crate) fn bound_request(
    dir: &Path,
    id: &str,
    asker: &str,
    recipient: &str,
    repair: Option<&[u8]>,
) -> Result<crate::events::Event, String> {
    let (ad, _) = address_meta(dir, asker)?;
    let (td, _) = address_meta(dir, recipient)?;
    let a = store::open(&ad).container();
    let t = store::open(&td).container();
    let event = crate::requests::bound_opening([&a, &t], id, repair).map_err(str::to_owned)?;
    for (path, uuid, slot, token) in [
        (
            &ad,
            &event.actor_session_id,
            &event.actor_slot,
            &event.actor_launch_id,
        ),
        (
            &td,
            &event.target_session_id,
            &event.target_slot,
            &event.target_launch_id,
        ),
    ] {
        if launch_id_at(
            path,
            slot.value().unwrap_or_default(),
            uuid.value().unwrap_or_default(),
        ) != token.value().unwrap_or_default()
        {
            return Err(
                "seat binding changed; report through your own lead and ask again".to_owned(),
            );
        }
    }
    Ok(event)
}

pub(crate) fn check_request_binding(
    dir: &Path,
    request: &crate::requests::Request,
    repair: Option<&[u8]>,
    asker_side: bool,
) -> Result<(), String> {
    use crate::requests::Pin;

    if is_external(&String::from_utf8_lossy(&request.from)) {
        return Ok(());
    }
    let asker = std::str::from_utf8(request.from_session.value().unwrap_or_default())
        .map_err(|_| "session damaged")?;
    let recipient = std::str::from_utf8(request.to_session.value().unwrap_or_default())
        .map_err(|_| "session damaged")?;
    // Resolve UUIDs before names through the record writer's participant owner.
    // Legacy or renamed role requests still require the complete strict opening.
    let home = crate::own_session(dir);
    let id = meta::session_id_in(dir);
    let other = crate::request_verb::other_ledger(dir, request, &home, &id)?.map(|(name, _)| name);
    let asker_pin = request.from_session_id.pin();
    let asker = match asker_pin {
        Pin::Id(v) if v != id => other.as_deref().ok_or("asker session unproven")?,
        Pin::None if !asker.is_empty() => asker,
        _ => home.as_str(),
    };
    if meta::meta_agent_role(&address_meta(dir, asker)?.1) == meta::MetaAgentRole::Absent {
        return Ok(());
    }
    // other_ledger visits the asker first. Only a local asker pin proves that
    // the peer lookup reached the recipient, including on withdrawal or repair.
    let recipient = match request.to_session_id.pin() {
        Pin::Id(v) if v == id => home.as_str(),
        Pin::Id(_) if asker_pin == Pin::Id(&id) => {
            other.as_deref().ok_or("recipient session unproven")?
        }
        Pin::None => recipient,
        _ => return Err("recipient session unproven".to_owned()),
    };
    check_role_request(
        dir,
        &String::from_utf8_lossy(&request.id),
        asker,
        recipient,
        repair,
        asker_side,
    )
}

/// The sole strict role-request rule: both ledgers, both live seats and the
/// physical endpoint authorized for this verb. Reply rechecks it under lock.
pub(crate) fn check_role_request(
    dir: &Path,
    id: &str,
    asker: &str,
    recipient: &str,
    repair: Option<&[u8]>,
    asker_side: bool,
) -> Result<(), String> {
    let (caller, _, _, uuid) = proven_caller(dir).map_err(|_| "seat binding caller unproven")?;
    let event = bound_request(dir, id, asker, recipient, repair)?;
    let (id, slot) = if asker_side {
        (&event.actor_session_id, &event.actor_slot)
    } else {
        (&event.target_session_id, &event.target_slot)
    };
    if id.value() != Some(uuid.as_str()) || slot.value() != caller.slot.as_deref() {
        return Err("seat binding caller differs".to_owned());
    }
    Ok(())
}

/// The asker's own binding for a withdrawal whose target session is gone or
/// whose target seat no longer wears the launch the ask recorded.
///
/// The target half of [`check_request_binding`] is not applied: there is no
/// live seat to deliver to, and requiring its ledger would keep the ask open.
/// The asker's launch and, for a role session, the calling pane still have to
/// match. An ordinary session keeps today's skip. No other seat passes.
///
/// # Errors
///
/// The asker binding does not hold, or the opening cannot be read.
pub(crate) fn asker_binding_holds(
    dir: &Path,
    request: &crate::requests::Request,
) -> Result<(), String> {
    if is_external(&String::from_utf8_lossy(&request.from)) {
        return Ok(());
    }
    let bytes = meta::read_bytes(dir).map_err(|error| error.to_string())?;
    if meta::meta_agent_role(&bytes) == meta::MetaAgentRole::Absent {
        return Ok(());
    }
    let (caller, _, _, uuid) = proven_caller(dir).map_err(|_| "seat binding caller unproven")?;
    let id = std::str::from_utf8(&request.id).map_err(|_| "session damaged")?;
    let event = newest_opening(&store::open(dir).container(), id).ok_or("missing opening")?;
    // The same emptiness rule as `bound_opening`. An absent session id still
    // matches `authorized` as Routed. An empty launch id compares equal to
    // `launch_id_at` of an empty id, so the checks below do not cover it.
    if [
        &event.actor_slot,
        &event.actor_session_id,
        &event.actor_launch_id,
    ]
    .iter()
    .any(|field| field.value().is_none_or(str::is_empty))
    {
        return Err(
            "legacy or incomplete seat binding; report through your own lead and ask again"
                .to_owned(),
        );
    }
    if event.actor_session_id.value() != Some(uuid.as_str())
        || event.actor_slot.value() != caller.slot.as_deref()
    {
        return Err("seat binding caller differs".to_owned());
    }
    let slot = event.actor_slot.value().unwrap_or("");
    let sid = event.actor_session_id.value().unwrap_or("");
    let token = event.actor_launch_id.value().unwrap_or("");
    if launch_id_at(dir, slot, sid) != token {
        return Err("seat binding changed; report through your own lead and ask again".to_owned());
    }
    Ok(())
}

/// The newest request opening of `id` in `dir`'s ledger.
pub(crate) fn opening_in(dir: &Path, id: &str) -> Option<crate::events::Event> {
    newest_opening(&store::open(dir).container(), id)
}

/// The last `ask`, `review` or assign of `id` in `bytes`.
fn newest_opening(bytes: &[u8], id: &str) -> Option<crate::events::Event> {
    let mut found = None;
    for line in crate::event_text::read_lines(bytes) {
        let Ok(text) = std::str::from_utf8(line) else {
            continue;
        };
        let Ok(event) = crate::events::Event::parse_line(text) else {
            continue;
        };
        if event.reference.as_deref() == Some(id) && crate::events::opens_request(&event.action) {
            found = Some(event);
        }
    }
    found
}

/// Entry routes without a resolved seat (goal/compact/spawn) use this same owner.
pub(crate) fn refuse_role_entry(dir: &Path, err: &mut impl Write) -> io::Result<bool> {
    refuse_spawn_entry(dir, err, false)
}

pub(crate) fn refuse_spawn_entry(
    dir: &Path,
    err: &mut impl Write,
    preview: bool,
) -> io::Result<bool> {
    let session = crate::own_session(dir);
    let (_, bytes) = match address_meta(dir, &session) {
        Ok(meta) => meta,
        Err(why) => {
            report_refusal(dir, "", &(&why).into(), Stage::BeforeInput, preview, err)?;
            return Ok(true);
        }
    };
    if meta::meta_agent_role(&bytes) == meta::MetaAgentRole::Absent {
        return Ok(false);
    }
    let main = meta::Meta::parse(&String::from_utf8_lossy(&bytes))
        .roster()
        .iter()
        .find(|row| row.slot == "main")
        .map(|row| row.name.clone())
        .unwrap_or_default();
    let route = resolve_on(&main, &session, dir)
        .map_err(|e| Refusal::Role(e.message()))
        .and_then(|(target, server)| {
            admit_agent_address(dir, &server, &target, AddressMode::Initiate).map(|_| ())
        });
    if let Err(why) = route {
        report_refusal(dir, "", &why, Stage::BeforeInput, preview, err)?;
        return Ok(true);
    }
    Ok(false)
}

// ---- the event ------------------------------------------------------------

/// Every member `ae_emit_event` writes for a tracked request, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventFields<'a> {
    /// `ts`.
    pub ts: Timestamp,
    /// `actor`.
    pub actor: &'a str,
    /// `action` — `ask` or `review`.
    pub action: &'a str,
    /// `target` — the resolved display ref, or the literal for a pane id
    /// without a stamp or an external sink.
    pub target: &'a str,
    /// `ref` — the request id.
    pub reference: &'a str,
    /// `actor_slot`.
    pub actor_slot: &'a str,
    /// `actor_session`.
    pub actor_session: &'a str,
    /// `target_slot`.
    pub target_slot: &'a str,
    /// `target_session`.
    pub target_session: &'a str,
    /// `actor_session_id` — the sender's meta `session_id`, or empty.
    pub actor_session_id: &'a str,
    /// `target_session_id` — the target's meta `session_id`, or empty.
    pub target_session_id: &'a str,
    /// Canonical socket path of the admitted target server, or empty.
    pub target_server: &'a str,
    /// Pane id of the admitted target, or empty.
    pub target_pane: &'a str,
    /// Canonical UUID of the admitted target session, or empty.
    pub target_session_uuid: &'a str,
    /// Canonical socket path of the calling pane's server, or empty.
    pub caller_server: &'a str,
    /// Calling pane id, or empty.
    pub caller_pane: &'a str,
    /// Canonical UUID of the calling pane's session, or empty.
    pub caller_session_uuid: &'a str,
    /// Named failed correlation (`CorrelationOutcome::name`): an identity
    /// existed, correlation was attempted and failed. Empty when correlated,
    /// and empty when no session identity existed to correlate — the key is
    /// then absent from the record, never `""` or `"unknown"`.
    pub identity_gap: &'a str,
    /// The raw body; flattened and capped here as the emitter does.
    pub summary: &'a str,
    /// `body_file` — the stored delivered text, or empty.
    pub body_file: &'a str,
}

impl<'a> EventFields<'a> {
    /// An event with no incarnation facts. Empty identity keys stay unwritten.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the event members; identity facts default empty"
    )]
    pub fn new(
        ts: Timestamp,
        actor: &'a str,
        action: &'a str,
        target: &'a str,
        reference: &'a str,
        actor_slot: &'a str,
        actor_session: &'a str,
        target_slot: &'a str,
        target_session: &'a str,
        summary: &'a str,
        body_file: &'a str,
    ) -> Self {
        Self {
            ts,
            actor,
            action,
            target,
            reference,
            actor_slot,
            actor_session,
            target_slot,
            target_session,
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
            body_file,
        }
    }

    /// Fill caller incarnation facts proved on both sides of a durable cut.
    #[must_use]
    pub fn with_caller(self, triple: Option<&'a IdentityTriple>) -> Self {
        let Some(triple) = triple else {
            return self;
        };
        Self {
            caller_server: &triple.server,
            caller_pane: &triple.pane,
            caller_session_uuid: &triple.session_uuid,
            ..self
        }
    }

    /// Fill target incarnation facts proved on both sides of a durable cut.
    #[must_use]
    pub fn with_target(self, triple: Option<&'a IdentityTriple>) -> Self {
        let Some(triple) = triple else {
            return self;
        };
        Self {
            target_server: &triple.server,
            target_pane: &triple.pane,
            target_session_uuid: &triple.session_uuid,
            ..self
        }
    }
}

/// Stamp target incarnation facts from the outcome.
///
/// RECORD, DO NOT BROADCAST: this boundary has no error stream at all — a
/// failed or changed proof is named on the durable record (`identity_gap`),
/// and nothing about identity is ever written to stderr.
pub(crate) fn stamp_target<'a>(
    fields: &EventFields<'a>,
    outcome: &'a CorrelationOutcome,
) -> EventFields<'a> {
    EventFields {
        identity_gap: outcome.name().unwrap_or(""),
        ..fields.with_target(outcome.triple())
    }
}

/// Stamp caller incarnation facts from the outcome.
///
/// RECORD, DO NOT BROADCAST: this boundary has no error stream at all — a
/// failed or changed proof is named on the durable record (`identity_gap`),
/// and nothing about identity is ever written to stderr.
pub(crate) fn stamp_caller<'a>(
    fields: &EventFields<'a>,
    outcome: &'a CorrelationOutcome,
) -> EventFields<'a> {
    EventFields {
        identity_gap: outcome.name().unwrap_or(""),
        ..fields.with_caller(outcome.triple())
    }
}

/// One event line, `\n` included.
///
/// The summary is rendered HERE, for the event's action, by
/// [`crate::state::summary_for`] — flattened and capped at
/// [`crate::state::REASON_MAX`] (600) characters for ordinary actions, keeps
/// `chat` lines and tabs under the 3500 cap, and keeps a `relay` caller audit
/// exact — as the emitter's arms render them. Callers hand the text raw; a
/// summary rendered twice would flatten a chat that the first pass had kept.
///
/// ```
/// use ae::time::Timestamp;
/// use ae::tracked::{EventFields, event_line};
///
/// let line = event_line(&EventFields {
///     ts: Timestamp::parse("2026-08-27T07:11:12Z").unwrap(),
///     actor: "cl:lead", action: "ask", target: "cl:w", reference: "ae-1",
///     actor_slot: "main", actor_session: "s", target_slot: "", target_session: "s",
///     actor_session_id: "", target_session_id: "",
///     target_server: "", target_pane: "", target_session_uuid: "",
///     caller_server: "", caller_pane: "", caller_session_uuid: "", identity_gap: "",
///     summary: "a\tq", body_file: "/s/messages/ae-1.ask.x.txt",
/// });
/// assert_eq!(
///     line,
///     "{\"ts\":\"2026-08-27T07:11:12Z\",\"actor\":\"cl:lead\",\"action\":\"ask\",\"target\":\"cl:w\",\"ref\":\"ae-1\",\"actor_slot\":\"main\",\"actor_session\":\"s\",\"target_session\":\"s\",\"summary\":\"a q\",\"body_file\":\"/s/messages/ae-1.ask.x.txt\"}\n"
/// );
/// ```
#[must_use]
pub fn event_line(fields: &EventFields<'_>) -> String {
    render_event_line(fields, false, None, None, &[])
}

/// A request opening written by a verb other than the ask helpers: the
/// common shape plus the asker's launch id, as an event-only opening carries.
#[must_use]
pub(crate) fn opening_line(
    fields: &EventFields<'_>,
    actor_launch: &str,
    extra: &[(&'static str, &str)],
) -> String {
    render_event_line(fields, false, None, Some((actor_launch, "")), extra)
}

/// The ONE `chat` record: a line the Telegram bridge forwards, written by
/// `actor`, addressed to no seat. It carries `reference` when nonempty, so a later
/// reader finds the line it owes by what it refers to: one append is then record
/// and delivery at once.
#[must_use]
pub fn chat_line_for(
    ts: crate::time::Timestamp,
    actor: &str,
    actor_slot: &str,
    reference: &str,
    text: &str,
) -> String {
    extra_chat(ts, actor, actor_slot, reference, text, &[])
}

pub(crate) fn extra_chat(
    ts: crate::time::Timestamp,
    actor: &str,
    actor_slot: &str,
    reference: &str,
    text: &str,
    extra: &[(&'static str, &str)],
) -> String {
    let fields = EventFields {
        ts,
        actor,
        action: "chat",
        target: "",
        reference,
        actor_slot,
        actor_session: "",
        target_slot: "",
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
        summary: text,
        body_file: "",
    };
    render_event_line(&fields, false, None, None, extra)
}

/// [`event_line`] plus the sender's launch binding and `extra` string members,
/// each written only when nonempty: the relay audit's own records.
#[must_use]
pub(crate) fn event_line_with(
    fields: &EventFields<'_>,
    actor_launch: &str,
    extra: &[(&'static str, &str)],
) -> String {
    render_event_line(fields, false, None, Some((actor_launch, "")), extra)
}

/// Render a delivered event, retaining submit uncertainty as an additive record
/// field rather than a broadcast summary.
#[must_use]
pub(crate) fn delivery_event_line(
    fields: &EventFields<'_>,
    verification: crate::deliver::DeliveryVerification,
    cross_session: bool,
) -> String {
    render_event_line(
        fields,
        cross_session,
        verification.unverifiable_marker(),
        None,
        &[],
    )
}

/// Render the row of a delivery that carried the fleet overview `key` names
/// ([`crate::events::Event::overview`]), left unconfirmed or not.
#[must_use]
pub(crate) fn overview_event_line(
    fields: &EventFields<'_>,
    key: &str,
    unverifiable: Option<&str>,
    unconfirmed: bool,
) -> String {
    let summary = if unconfirmed {
        unconfirmed_summary(fields.summary)
    } else {
        fields.summary.to_owned()
    };
    let fields = EventFields {
        summary: &summary,
        ..*fields
    };
    render_event_line(&fields, false, unverifiable, None, &[("overview", key)])
}

/// Render the common event shape, optionally carrying delivery and route facts.
fn render_event_line(
    fields: &EventFields<'_>,
    cross_session: bool,
    unverifiable: Option<&str>,
    launches: Option<(&str, &str)>,
    extra: &[(&'static str, &str)],
) -> String {
    let mut members = vec![("ts", Value::Str(fields.ts.to_string()))];
    if let Some(reason) = unverifiable {
        members.push(("unverifiable", Value::Str(reason.to_owned())));
    }
    members.extend([
        ("actor", Value::Str(fields.actor.to_owned())),
        ("action", Value::Str(fields.action.to_owned())),
    ]);
    let summary = state::summary_for(fields.action, fields.summary);
    for (key, value) in [
        ("target", fields.target),
        ("ref", fields.reference),
        ("actor_slot", fields.actor_slot),
        ("actor_session", fields.actor_session),
        ("target_slot", fields.target_slot),
        ("target_session", fields.target_session),
        ("actor_session_id", fields.actor_session_id),
        ("target_session_id", fields.target_session_id),
        ("target_server", fields.target_server),
        ("target_pane", fields.target_pane),
        ("target_session_uuid", fields.target_session_uuid),
        ("caller_server", fields.caller_server),
        ("caller_pane", fields.caller_pane),
        ("caller_session_uuid", fields.caller_session_uuid),
        ("identity_gap", fields.identity_gap),
        ("summary", summary.as_str()),
        ("body_file", fields.body_file),
    ]
    .into_iter()
    .chain(extra.iter().copied())
    {
        if !value.is_empty() {
            members.push((key, Value::Str(value.to_owned())));
        }
    }
    if cross_session {
        members.push(("cross_session", Value::Bool(true)));
    }
    if let Some((actor, target)) = launches {
        for (key, value) in [("actor_launch_id", actor), ("target_launch_id", target)] {
            if !value.is_empty() {
                members.push((key, Value::Str(value.to_owned())));
            }
        }
    }
    let mut line = Value::obj(members).render();
    line.push('\n');
    line
}

/// Render the summary of a delivery whose submit was not confirmed.
///
/// The body file remains the recovery source, while the event makes the
/// uncertainty visible to `requests` and `events-tail` without changing the
/// frozen event shape.
pub(crate) const UNCONFIRMED_SUMMARY_PREFIX: &str = "[unconfirmed] ";

#[must_use]
pub(crate) fn unconfirmed_summary(summary: &str) -> String {
    format!("{UNCONFIRMED_SUMMARY_PREFIX}{summary}")
}

/// What an unconfirmed row's summary adds when the composer did not show the
/// pasted payload ([`crate::deliver::Failure::Unproved`]): no later cycle may
/// submit that paste, whatever the composer shows then.
pub(crate) const UNPROVED_SUMMARY_PREFIX: &str = "[unproved] ";

pub(crate) fn summary_is_unconfirmed(summary: Option<&str>) -> bool {
    summary.is_some_and(|summary| summary.starts_with(UNCONFIRMED_SUMMARY_PREFIX))
}

/// Render an event for a delivery whose submit was not confirmed.
#[must_use]
pub(crate) fn unconfirmed_event_line(fields: &EventFields<'_>) -> String {
    render_unconfirmed_event_line(fields, false)
}

/// Render an unconfirmed cross-session event.
#[must_use]
pub(crate) fn cross_session_unconfirmed_event_line(fields: &EventFields<'_>) -> String {
    render_unconfirmed_event_line(fields, true)
}

fn render_unconfirmed_event_line(fields: &EventFields<'_>, cross_session: bool) -> String {
    let summary = unconfirmed_summary(fields.summary);
    let fields = EventFields {
        summary: &summary,
        ..*fields
    };
    render_event_line(&fields, cross_session, None, None, &[])
}

/// Whether `body` holds [`CROSS_SESSION_FLAG`] as a word of its own: the flag
/// typed AFTER the recipient. There it is message text and grants nothing; a
/// refusal that finds it says where the flag counts.
fn flag_typed_after_the_recipient(body: &str) -> bool {
    body.split_whitespace()
        .any(|word| word == CROSS_SESSION_FLAG)
}

/// Refuse a resolved target outside `caller_session` unless the caller supplied
/// [`CROSS_SESSION_FLAG`] before the recipient. `body` is the message words the
/// caller typed after it, read only to word the refusal. Resolution
/// deliberately precedes this check, so an unknown target keeps its existing
/// resolution error.
///
/// # Errors
///
/// Only a failure to write the refusal to `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the boundary audit needs the resolved route and caller identity spelled out"
)]
pub fn refuse_cross_session(
    dir: &Path,
    helper: &str,
    allowed: bool,
    typed_target: &str,
    body: &str,
    resolved: &Resolved,
    actor: &str,
    actor_slot: &str,
    caller_session: &str,
    now: Timestamp,
    err: &mut impl Write,
) -> io::Result<bool> {
    if let Err(why) = admit_agent_address(
        dir,
        &pane_server_for(dir, resolved),
        resolved,
        address_mode(actor),
    ) {
        refuse_as(dir, actor, &why, Stage::BeforeInput, err)?;
        return Ok(true);
    }
    if allowed || resolved.session.is_empty() || resolved.session == caller_session {
        return Ok(false);
    }
    let canonical = resolved.agent.strip_prefix('@').map_or_else(
        || {
            let agent = if resolved.agent.is_empty() {
                resolved.pane.as_str()
            } else {
                resolved.agent.as_str()
            };
            format!("{}:{agent}", resolved.session)
        },
        ToOwned::to_owned,
    );
    let refusal = if flag_typed_after_the_recipient(body) {
        format!(
            "ae: {helper} to {canonical} (typed {typed_target}) REFUSED — another ae session; {CROSS_SESSION_FLAG} counts only before the recipient: {helper} {CROSS_SESSION_FLAG} {typed_target} …"
        )
    } else {
        format!(
            "ae: {helper} to {canonical} (typed {typed_target}) REFUSED — another ae session; pass {CROSS_SESSION_FLAG} to send there"
        )
    };
    let line = event_line(&EventFields {
        ts: now,
        actor,
        action: "refused",
        target: &canonical,
        reference: "",
        actor_slot,
        actor_session: caller_session,
        target_slot: &resolved.slot,
        target_session: &resolved.session,
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: &refusal,
        body_file: "",
    });
    // The refusal itself remains the one promised diagnostic even if its
    // audit append cannot be made; no delivery is attempted either way.
    let _ = participant_dir(dir, caller_session).and_then(|caller_dir| {
        store::open(&caller_dir)
            .append_event(&line)
            .map_err(io::Error::from)
    });
    writeln!(err, "{refusal}")?;
    Ok(true)
}

fn pane_server_for(dir: &Path, resolved: &Resolved) -> ServerId {
    named_server(dir, &resolved.session, &crate::own_session(dir))
        .unwrap_or_else(|_| pane_server(dir))
}

/// The two participants in one authorized cross-session delivery.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CrossSession<'a> {
    /// The physical caller's session, or the helper session for a pane-less
    /// caller.
    pub caller: &'a str,
    /// The resolved target pane's session.
    pub target: &'a str,
}

/// Append one ordinary event to the helper ledger, or one cross-session event
/// to both participant ledgers.
pub(crate) fn append_delivery_event(
    dir: &Path,
    line: &str,
    cross_session: Option<CrossSession<'_>>,
) -> io::Result<()> {
    let Some(cross_session) = cross_session else {
        return store::open(dir).append_event(line).map_err(io::Error::from);
    };
    let caller_dir = participant_dir(dir, cross_session.caller)?;
    let target_dir = participant_dir(dir, cross_session.target)?;
    store::open(&caller_dir)
        .append_event(line)
        .map_err(io::Error::from)?;
    if target_dir == caller_dir {
        return Ok(());
    }
    store::open(&target_dir)
        .append_event(line)
        .map_err(io::Error::from)
}

/// One participant's directory under the helper's sessions root.
pub(crate) fn participant_dir(dir: &Path, session: &str) -> io::Result<std::path::PathBuf> {
    if !crate::session_launch::name::is_session_name(session) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid participant session '{session}'"),
        ));
    }
    let Some(sessions) = dir.parent() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session directory has no parent",
        ));
    };
    Ok(sessions.join(session))
}

// ---- the run --------------------------------------------------------------

/// Who is asking: the display ref and the routing slot (empty for an
/// `AE_SENDER_OVERRIDE` caller, which has no pane).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// The event's `actor` and the message's `from`.
    pub display: String,
    /// The event's `actor_slot`, or empty.
    pub slot: String,
    /// The physical caller's tmux session, or empty for a pane-less actor.
    pub session: String,
}

/// The session id a routed end pins beside its slot and session name: the
/// meta `session_id` of `session`, read beside `dir`. Empty for an end with
/// no slot, which a session id cannot route, and when the meta records none.
pub(crate) fn routing_id(dir: &Path, slot: &str, session: &str, own_session: &str) -> String {
    if slot.is_empty() {
        return String::new();
    }
    if session.is_empty() || session == own_session {
        return crate::meta::session_id_in(dir);
    }
    participant_dir(dir, session)
        .map(|other| crate::meta::session_id_in(&other))
        .unwrap_or_default()
}

/// The physical caller's session, or the helper session for a pane-less actor.
fn sender_session<'a>(sender: &'a Sender, own_session: &'a str) -> &'a str {
    if sender.session.is_empty() {
        own_session
    } else {
        &sender.session
    }
}

/// An outside caller cannot use `send` into the orchestrator role either.
/// The role refusal takes precedence even when the guard cannot rule out the role.
fn refuse_missing_sender(
    dir: &Path,
    own_session: &str,
    action: &str,
    target: &str,
    err: &mut impl Write,
) -> io::Result<()> {
    if !is_external(target)
        && let Ok((resolved, server)) = resolve_on(target, own_session, dir)
        && !resolved.session.is_empty()
    {
        pin_participant(dir, &resolved.session, own_session);
        if let Err(why @ Refusal::Role(_)) =
            admit_agent_address(dir, &server, &resolved, AddressMode::Initiate)
        {
            return refuse_address(dir, why, err);
        }
    }
    writeln!(
        err,
        "ae: {action} REFUSED — no caller identity, so use send for a message that needs no answer."
    )
}

/// Resolve and admit one tracked pane route before any delivery is attempted;
/// the proved seat's `seat` admits another session and is bound to the
/// admitted target.
#[allow(
    clippy::too_many_arguments,
    reason = "the route's inputs plus the proved seat's dispatch"
)]
fn admitted_route(
    kind: Kind,
    dir: &Path,
    parsed: &Parsed,
    sender: &Sender,
    own_session: &str,
    now: Timestamp,
    (seat, direct): (Option<&mut Dispatch>, bool),
    err: &mut impl Write,
) -> io::Result<Result<(Resolved, ServerId, bool), u8>> {
    let (resolved, server) = match resolve_on(&parsed.target, own_session, dir) {
        Ok(resolved) => resolved,
        Err(why) => {
            writeln!(err, "{}", why.message())?;
            if direct {
                writeln!(err, "{NOT_PASTED}")?;
            }
            return Ok(Err(EXIT_FAILED));
        }
    };
    let caller_session = sender_session(sender, own_session);
    pin_participant(dir, &resolved.session, own_session);
    if refuse_cross_session(
        dir,
        kind.action(),
        parsed.cross_session || seat.is_some(),
        &parsed.target,
        &parsed.body,
        &resolved,
        &sender.display,
        &sender.slot,
        caller_session,
        now,
        err,
    )? {
        return Ok(Err(EXIT_FAILED));
    }
    if let Err(why) = store::binding::check() {
        writeln!(
            err,
            "ae: {} refused because {why}, so nothing was typed",
            kind.action()
        )?;
        return Ok(Err(EXIT_FAILED));
    }
    if let Some(seat) = seat {
        seat.bind(&parsed.target, &resolved.session);
    }
    let cross_session = resolved.session != caller_session;
    Ok(Ok((resolved, server, cross_session)))
}

/// The name a request shows for its target: the resolved agent, or the
/// address as typed when the pane carries no agent.
fn display_target(typed: &str, resolved: &Resolved) -> String {
    if resolved.agent.is_empty() {
        typed.to_owned()
    } else {
        resolved.agent.clone()
    }
}

/// Clear `launch` unless the launch id of `slot` at `dir` still reads the
/// same after the delivery: a relaunch during it keeps no stale id.
fn keep_launch(launch: &mut String, dir: &Path, slot: &str, session_id: &str) {
    if *launch != launch_id_at(dir, slot, session_id) {
        launch.clear();
    }
}

/// A missing, damaged or foreign incarnation never becomes a guessed stamp.
pub(crate) fn launch_id_at(dir: &Path, slot: &str, session_id: &str) -> String {
    if !is_slot(slot) || session_id.is_empty() {
        return String::new();
    }
    let Ok(bytes) = meta::read_bytes(dir) else {
        return String::new();
    };
    if meta::sole_value(&bytes, "session_id") != Some(session_id.as_bytes()) {
        return String::new();
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return String::new();
    };
    let parsed = meta::Meta::parse(text);
    parsed.launch_id(slot).unwrap_or_default().to_owned()
}

#[allow(
    clippy::too_many_arguments,
    reason = "event-only opening retains the same explicit helper inputs"
)]
fn record_external_opening(
    kind: Kind,
    dir: &Path,
    sender: &Sender,
    parsed: &Parsed,
    own_session: &str,
    now: Timestamp,
    req_id: &str,
    err: &mut impl Write,
) -> io::Result<u8> {
    let action = kind.action();
    let caller_session = sender_session(sender, own_session);
    pin_route(dir, caller_session, own_session, &parsed.target);
    let caller_id = routing_id(dir, &sender.slot, caller_session, own_session);
    let caller_dir = target_meta_dir(dir, caller_session, own_session);
    let actor_launch = launch_id_at(&caller_dir, &sender.slot, &caller_id);
    let line = render_event_line(
        &EventFields {
            actor_session_id: &caller_id,
            ..EventFields::new(
                now,
                &sender.display,
                action,
                &parsed.target,
                req_id,
                &sender.slot,
                caller_session,
                "",
                "",
                &parsed.body,
                "",
            )
        },
        false,
        None,
        Some((&actor_launch, "")),
        &[],
    );
    if let Err(why) = store::open(dir).append_event(&line) {
        writeln!(err, "ae: {action} {req_id} not recorded: {why}")?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

/// Run a tracked request end to end; a request it opens prints its id, as
/// `opened` says.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
pub fn run(
    kind: Kind,
    dir: &Path,
    tail: &[String],
    sender: Option<&Sender>,
    own_session: &str,
    now: Timestamp,
    entropy: u64,
    defer: std::time::Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    run_with(
        kind,
        dir,
        tail,
        sender,
        own_session,
        now,
        entropy,
        defer,
        Extra::default(),
        out,
        err,
    )
}

/// What a delivery did to the target's input, as the typed result says: the
/// relay's transport outcome, apart from whether a request was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receipt {
    /// Codex holds the message until a turn accepts it.
    Queued,
    /// A busy Claude Code client holds the message and reads it at its next step.
    Held,
    /// The submit was proved: the input box read clear after Enter.
    Sent,
    /// Text may have reached the input and its submit is unproved.
    Uncertain,
    /// Nothing was submitted.
    NotDelivered,
}

impl Receipt {
    /// The word a relay prints and journals for it.
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Queued | Self::Held => "queued",
            Self::Sent => "sent",
            Self::Uncertain => "uncertain",
            Self::NotDelivered => "not-delivered",
        }
    }

    /// What a success line says before the outcome word about the recipient
    /// `name`; empty for every other receipt.
    pub(crate) fn advice(self, name: &str) -> String {
        match self {
            Self::Queued => {
                "The client may still deliver this message. Do not send it again.".to_owned()
            }
            Self::Held => format!(
                "{name} is busy and has the message; it reads it at its next step unless that turn is interrupted. Do not send it again."
            ),
            Self::Sent | Self::Uncertain | Self::NotDelivered => String::new(),
        }
    }

    /// The receipt `delivery` earns; `redirected` for a carry that keeps its
    /// draft at the recipient. A relay's carry is never redirected.
    pub(crate) fn of(
        delivery: &Result<crate::deliver::Delivered, crate::deliver::Failure>,
        redirected: bool,
    ) -> Self {
        use crate::deliver::{DeliveryVerification, Failure};
        match delivery {
            Ok(delivered) => match delivered.verification {
                DeliveryVerification::Verified => Self::Sent,
                DeliveryVerification::Unverifiable(reason) if reason.held() => Self::Held,
                DeliveryVerification::Unverifiable(reason) if reason.queued() => Self::Queued,
                DeliveryVerification::Unverifiable(_) => Self::Uncertain,
            },
            Err(
                Failure::Unconfirmed { notice: false, .. }
                | Failure::Held { .. }
                | Failure::Unproved { .. }
                | Failure::Paste { .. }
                | Failure::Unstaged { .. }
                | Failure::Steered { .. }
                | Failure::Gone {
                    stage: Stage::Entered,
                    ..
                },
            ) => Self::Uncertain,
            // A redirect keeps its draft at the recipient when any part may
            // still be staged or submitted there.
            Err(
                Failure::Refused {
                    stage: Stage::Pasted | Stage::Entered,
                    ..
                }
                | Failure::Gone {
                    stage: Stage::Pasted,
                    ..
                }
                | Failure::Unconfirmed { notice: true, .. },
            ) if redirected => Self::Uncertain,
            Err(_) => Self::NotDelivered,
        }
    }
}

/// Why a relay was not delivered, as the arm that failed names it: one word of
/// a closed set, set where the error is made and never read back out of its
/// sentence. Each word says what the orchestrator can do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReasonClass {
    /// The target's lease or an admission is held: a retry can take it.
    Held,
    /// The relay cap is full: withdraw an open ask, or wait for one to close.
    CapFull,
    /// The claimed incarnation is gone: do not reuse the old id.
    SessionReplaced,
    /// The session, agent, name, server, roster or lead pair is not there.
    TargetMissing,
    /// The pane is a shell or the agent is not running: relaunch.
    TargetStopped,
    /// The composer, a refusal of it, or a running turn blocked the paste.
    PaneBusy,
    /// A person has to answer the pane.
    HumanPrompt,
    /// The pane was not proved live, so nothing was pasted.
    PaneUnproven,
    /// The caller proof failed.
    Caller,
    /// The journal or the claim body could not be stored or read.
    Journal,
    /// The carry failed after the locks.
    Delivery,
    /// None of the actions above: the sentence says what happened.
    Other,
    /// The argv is wrong; before the claim only.
    Usage,
}

impl ReasonClass {
    /// The word a relay prints and journals first in its reason.
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::CapFull => "cap-full",
            Self::SessionReplaced => "session-replaced",
            Self::TargetMissing => "target-missing",
            Self::TargetStopped => "target-stopped",
            Self::PaneBusy => "pane-busy",
            Self::HumanPrompt => "human-prompt",
            Self::PaneUnproven => "pane-unproven",
            Self::Caller => "caller",
            Self::Journal => "journal",
            Self::Delivery => "delivery",
            Self::Other => "other",
            Self::Usage => "usage",
        }
    }
}

/// What a failed delivery's variant tells a relay's reason: its input may have
/// reached the pane, so the outcome is no refusal and has no reason, or the
/// class the failure names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Text may have reached the input: no reason, whatever the receipt word.
    Reached,
    /// A busy steer's paste may have landed in a running turn: no reason,
    /// and the line is never sent or offered again, whatever its journal
    /// read says ([`crate::deliver::Failure::Steered`]).
    Steered,
    /// Nothing was submitted, for this reason.
    Class(ReasonClass),
}

/// One failed delivery as a relay's reason reads it: what its variant names,
/// and the diagnostic lines the delivery itself wrote for it — nothing the
/// carry wrote before or after the delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    /// What the failure's variant names.
    pub(crate) fault: Fault,
    /// Every byte the delivery wrote to its error stream, as written.
    pub(crate) said: String,
    /// What a queued attempt may wait for before it tries again; `None` waits
    /// for nothing ([`FailedFault::waitable`]).
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "the console's waiting model reads it in the next slice"
        )
    )]
    pub(crate) wait: Option<WaitClass>,
    /// An address refusal: how far the delivery got, and whether the bound
    /// seat itself was proven changed.
    pub(crate) refused: Option<Refused>,
}

/// What a queued attempt that typed nothing waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "the console's waiting model uses every class in the next slice"
    )
)]
pub(crate) enum WaitClass {
    /// A draft in the composer.
    Draft,
    /// A person at the pane.
    Attention,
    /// A composer that could not be read.
    Unreadable,
    /// A prompt only a person may answer.
    Prompt,
    /// A Codex pane showing another agent.
    Subagent,
    /// A running turn or a service wait.
    Busy,
    /// A dictation, or a voice footer that could not be read.
    Voice,
    /// Another delivery's target lock.
    Lock,
    /// A dialog the input box sits behind.
    Dialog,
    /// The agent is not running.
    NotRunning,
    /// The console admission is held.
    Held,
    /// The relay cap is full.
    CapFull,
    /// A running turn the line will steer: the orchestrator's busy main codex
    /// seat proved it can take the line now.
    Steer,
    /// A running turn the line is too long to steer: it waits for the turn
    /// to end.
    TooLong,
    /// A running turn whose pane keeps too few rows for the line to steer
    /// whole: it waits for the turn to end, and steers in a larger pane.
    PaneFit,
}

/// What the owner can do about a delivery held by [`WaitClass::Draft`].
pub(crate) const DRAFT_HELP: &str =
    "its input box holds unsent text. Check the pane and send or clear that text.";

impl WaitClass {
    /// The word a queued row shows for this wait.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "the console's waiting rows read it in the next slice"
        )
    )]
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Attention => "attention",
            Self::Unreadable => "unreadable",
            Self::Prompt => "prompt",
            Self::Subagent => "sub-agent view",
            Self::Busy => "busy",
            Self::Voice => "voice",
            Self::Lock => "lock",
            Self::Dialog => "dialog",
            Self::NotRunning => "not-running",
            Self::Held => "held",
            Self::CapFull => "cap-full",
            Self::Steer => "busy — will steer the running turn",
            Self::TooLong => "too long to steer, Codex busy",
            Self::PaneFit => "too long for this pane to steer, Codex busy",
        }
    }
}

/// An address refusal of one delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused {
    /// How far the delivery got before the refusal.
    pub(crate) stage: Stage,
    /// Whether the refusal proved the bound or expected seat changed, rather
    /// than only that it could not be read.
    pub(crate) changed: bool,
}

/// An error stream that keeps a copy of what it forwards.
pub(crate) struct Kept<'a, W: Write> {
    err: &'a mut W,
    kept: Vec<u8>,
}

impl<W: Write> Write for Kept<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.err.write(buf)?;
        self.kept
            .extend_from_slice(buf.get(..written).unwrap_or_default());
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.err.flush()
    }
}

/// Run `deliver` against `err`, and, when it failed and `slot` is given, leave
/// in `slot` what the failure names and exactly what `deliver` wrote.
pub(crate) fn keep_failed<T, F: FailedFault, W: Write>(
    slot: Option<&mut Option<Failed>>,
    err: &mut W,
    deliver: impl FnOnce(&mut Kept<'_, W>) -> io::Result<Result<T, F>>,
) -> io::Result<Result<T, F>> {
    let mut kept = Kept {
        err,
        kept: Vec::new(),
    };
    let delivery = deliver(&mut kept)?;
    if let (Some(slot), Err(failure)) = (slot, &delivery) {
        *slot = Some(Failed {
            fault: failure.fault(),
            said: String::from_utf8_lossy(&kept.kept).into_owned(),
            wait: failure.waitable(),
            refused: failure.refused_at().map(|stage| Refused {
                stage,
                changed: false,
            }),
        });
    }
    Ok(delivery)
}

/// A delivery failure that names its relay fault.
pub(crate) trait FailedFault {
    /// What this failure tells a relay's reason.
    fn fault(&self) -> Fault;

    /// What a queued attempt may wait for after this failure; `None`, the
    /// default, waits for nothing.
    fn waitable(&self) -> Option<WaitClass> {
        None
    }

    /// The recovery file of a draft stopped before its first Enter.
    fn held_body(&self) -> Option<&str> {
        None
    }

    /// How far a delivery refused by an address re-proof got; `None`, the
    /// default, is no such refusal.
    fn refused_at(&self) -> Option<Stage> {
        None
    }

    /// How far the message may have got where the failure's own line leaves
    /// that open ([`record_told`]); `None`, the default, adds nothing.
    fn may_have_reached(&self) -> Option<Stage> {
        None
    }
}

/// What marks an opening as a dispatcher's relay: the keys it records beside
/// the actor `console:local`, and the frame its text takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RelayStamp {
    /// The relaying orchestrator's canonical session id: `relay_origin`.
    pub(crate) origin: String,
    /// `bound`, `attested` or `interim`: `relay_mode`.
    pub(crate) mode: &'static str,
    /// The ask id a bound relay copied: `owner_input`.
    pub(crate) owner_input: Option<String>,
}

impl RelayStamp {
    /// The opening's relay keys, in the order they are recorded.
    fn keys(&self) -> Vec<(&'static str, &str)> {
        let mut keys = vec![
            ("relay_origin", self.origin.as_str()),
            ("relay_mode", self.mode),
        ];
        if let Some(input) = self.owner_input.as_deref() {
            keys.push(("owner_input", input));
        }
        keys
    }
}

/// The action of the audit row the orchestrator seat writes BEFORE an action
/// it runs: no effect happens unless this row is in its own journal.
pub const DISPATCH_REQUEST: &str = "dispatch-request";

/// A tap proved for this target. Only a dispatch request spends the ask.
pub(crate) const SOLO_APPROVAL: &str = "solo-approval";

/// The action of the audit row that closes a [`DISPATCH_REQUEST`] under the
/// same `ref`.
pub const DISPATCH_RESULT: &str = "dispatch-result";

/// The prefix of a dispatch's `ref`.
const DISPATCH_PREFIX: &str = "dispatch";

/// G4: one action the proved orchestrator seat runs, as both audit rows
/// record it in the seat's own journal — who (the seat and the one
/// observation that proved it), what (`verb` and `target`), the target's
/// uuid, and the owner input that authorized it, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    /// The seat's own session directory: the journal both rows go to.
    pub(crate) dir: PathBuf,
    /// The seat's session name.
    pub(crate) session: String,
    /// The seat's canonical session uuid.
    pub(crate) uuid: String,
    /// The seat's slot.
    pub(crate) slot: String,
    /// The calling pane.
    pub(crate) pane: String,
    /// The calling pane's server socket path.
    pub(crate) server: String,
    /// The row pair's `ref`.
    pub(crate) reference: String,
    /// The verb: `stop`, `rename`, `start`, `create`, `resume`, `send`, `ask`,
    /// `review`, `interrupt` or `resubmit`.
    pub(crate) verb: &'static str,
    /// The target as typed: a session, `session:agent`, or a rename's
    /// `old new`.
    pub(crate) target: String,
    /// The target's session name.
    pub(crate) target_session: String,
    /// The target's canonical uuid; empty before a create made one.
    pub(crate) target_uuid: String,
    /// The owner input that authorizes the action.
    pub(crate) owner_input: Option<String>,
    /// Whether a helper bound this dispatch to its resolved target and wrote
    /// the request row ([`Dispatch::request_admitted`]).
    pub(crate) requested: bool,
}

impl Dispatch {
    /// Bind this dispatch to the target a helper resolved: `typed` is the
    /// address as typed and `session` the session it resolved to. No write.
    pub(crate) fn bind(&mut self, typed: &str, session: &str) {
        typed.clone_into(&mut self.target);
        session.clone_into(&mut self.target_session);
    }

    /// Write the request row once `guard` admitted the target, before any
    /// input: the target uuid is the one the pane's live session and the
    /// record's `session_id` agreed on in the SAME snapshot the guard proved,
    /// and the guard requires that agreement at every later check. A target
    /// without that agreement refuses.
    ///
    /// # Errors
    ///
    /// Why the row was not written; the helper then delivers nothing.
    pub(crate) fn request_admitted(&mut self, guard: &AddressGuard<'_>) -> Result<(), String> {
        let uuid = guard
            .audited_uuid()
            .map_err(|why| format!("{why} for the target session {}", self.target_session))?;
        self.target_uuid = uuid;
        self.request()?;
        self.requested = true;
        Ok(())
    }

    /// Refuse a delivery whose request row [`Self::request_admitted`] could
    /// not write; nothing was sent.
    ///
    /// # Errors
    ///
    /// Only a failure to write `err`.
    pub(crate) fn refuse(&self, why: &str, err: &mut impl Write) -> io::Result<()> {
        writeln!(
            err,
            "ae: {} REFUSED — ae could not record the orchestrator's dispatch ({why}). Nothing was sent.",
            self.verb
        )
    }

    /// A fresh dispatch `ref`.
    #[must_use]
    pub(crate) fn reference(now: Timestamp, entropy: u64) -> String {
        request_id(DISPATCH_PREFIX, now, entropy)
    }

    /// One audit row of this dispatch.
    fn line(&self, action: &str, summary: &str, choice: Option<&str>) -> String {
        let fields = EventFields {
            actor_session_id: &self.uuid,
            target_session_id: &self.target_uuid,
            target_session_uuid: &self.target_uuid,
            caller_server: &self.server,
            caller_pane: &self.pane,
            caller_session_uuid: &self.uuid,
            ..EventFields::new(
                Timestamp::now(),
                ORCHESTRATOR_DISPLAY,
                action,
                &self.target,
                &self.reference,
                &self.slot,
                &self.session,
                "",
                &self.target_session,
                summary,
                "",
            )
        };
        let extra: Vec<(&'static str, &str)> = self
            .owner_input
            .iter()
            .map(|id| ("owner_input", id.as_str()))
            .chain(choice.map(|value| ("choice", value)))
            .collect();
        render_event_line(&fields, false, None, None, &extra)
    }

    /// When the journal `bytes` record a [`DISPATCH_REQUEST`] that carries owner
    /// input `id`: its timestamp. A row that names the id and does not parse
    /// fails closed.
    fn spent_owner_input(&self, bytes: &[u8], id: &str) -> Result<Option<String>, String> {
        let text = String::from_utf8_lossy(bytes);
        for line in text.lines().filter(|line| line.contains(id)) {
            let event = crate::events::Event::parse_line(line).map_err(|why| {
                format!("a journal row that names owner input {id} does not parse ({why:?})")
            })?;
            if event.action == DISPATCH_REQUEST && event.owner_input.as_deref() == Some(id) {
                // Only solo requests for distinct sessions may share an ask.
                // A missing UUID or a different action keeps the global refusal.
                if self.verb == "solo"
                    && event.target_session_uuid.as_deref().is_some_and(|uuid| {
                        crate::archive::is_canonical_uuid(uuid) && uuid != self.target_uuid
                    })
                    && let Some(name) = event.target_session.value()
                    && name != self.target_session
                    && event
                        .summary
                        .as_deref()
                        .and_then(|line| line.strip_prefix("solo "))
                        == Some(name)
                {
                    continue;
                }
                return Ok(Some(event.ts.to_string()));
            }
        }
        Ok(None)
    }

    /// Record the choice before a busy turn can postpone the drop.
    pub(crate) fn approve_solo(&self) -> Result<(), String> {
        store::open(&self.dir)
            .append_event(&self.line(SOLO_APPROVAL, &self.target, None))
            .map_err(|why| why.to_string())
    }

    /// Write the request row before any effect, under the seat journal's
    /// lock. With an owner input, the same hold first proves no earlier
    /// request row spent it. A solo ask admits one drop per session.
    ///
    /// # Errors
    ///
    /// Why the row was not written; the caller then changes nothing.
    pub(crate) fn request(&self) -> Result<(), String> {
        self.request_with_choice(None)
    }

    pub(crate) fn request_with_choice(&self, choice: Option<&str>) -> Result<(), String> {
        let hold = store::open(&self.dir)
            .hold_events()
            .map_err(|why| why.to_string())?;
        if let Some(id) = self.owner_input.as_deref() {
            let journal = match hold.read() {
                store::SourceRead::Absent => Vec::new(),
                store::SourceRead::Ready(bytes) => bytes,
                store::SourceRead::Invalid(what) => {
                    return Err(format!("the orchestrator's journal is {what}"));
                }
                store::SourceRead::Unreadable(why) => {
                    return Err(format!("the orchestrator's journal is unreadable: {why}"));
                }
            };
            if let Some(when) = self.spent_owner_input(&journal, id)? {
                let rule = if self.verb == "solo" {
                    "one stored owner word authorizes one drop per session"
                } else {
                    "one stored owner word authorizes one action"
                };
                return Err(format!(
                    "owner input {id} already authorized the dispatch recorded at {when}; {rule}"
                ));
            }
        }
        let summary = format!("{} {}", self.verb, self.target);
        hold.append_event(&self.line(DISPATCH_REQUEST, &summary, choice))
            .map_err(|why| why.to_string())
    }

    /// Write the result row: `ok`, `refused` or `failed (exit N)` for `code`.
    ///
    /// # Errors
    ///
    /// Why the row was not written; the effect already happened.
    pub(crate) fn result(&self, outcome: &str) -> Result<(), String> {
        let summary = format!("{} {}: {outcome}", self.verb, self.target);
        store::open(&self.dir)
            .append_event(&self.line(DISPATCH_RESULT, &summary, None))
            .map_err(|why| why.to_string())
    }
}

/// The outcome word of a dispatch result for exit `code`.
#[must_use]
pub(crate) fn dispatch_outcome(code: u8) -> String {
    if code == 0 {
        "ok".to_owned()
    } else {
        format!("failed (exit {code})")
    }
}

/// A bare seat needs its physical session when the reader is elsewhere.
/// A foreign helper already supplied the full name. Keep the journal spelling.
pub(crate) fn qualified_sender(actor: &str, session: &str, target: &str) -> Option<String> {
    (!session.is_empty() && session != target && crate::config::is_agent_name(actor))
        .then(|| format!("@{session}:{actor}"))
}

/// The DISPLAY sender and the delivered text of an ask. A relay uses
/// [`compose_relay`] under the dispatcher's name. Otherwise [`compose_footer`]
/// uses [`display_sender`] of the name the caller supplies. For a target in
/// another session the caller qualifies a bare seat as `@session:seat` using
/// the sender's physical session. The delivery event keeps the original name.
fn framed_ask<'a>(
    kind: Kind,
    (relay, quote): (Option<&RelayStamp>, Option<&str>),
    sender: &'a str,
    req_id: &str,
    parsed: &Parsed,
    reply_cmd: &str,
    style_in_context: bool,
) -> (&'a str, String) {
    if relay.is_some() {
        return (
            ORCHESTRATOR_DISPLAY,
            compose_relay(req_id, &parsed.body, reply_cmd),
        );
    }
    let rendered = display_sender(sender);
    let quoted = quote.map(|text| format!("{reply_cmd}{QUOTE_HEAD}{}»", excerpt(text)));
    (
        rendered,
        compose_footer(
            kind,
            req_id,
            rendered,
            &parsed.body,
            quoted.as_deref().unwrap_or(reply_cmd),
            style_in_context,
        ),
    )
}

/// Whether the context the seat at `slot` was started with carries
/// [`CHAT_REPLY_STYLE`]: the ONE owner of the short or the long chat footer.
/// True only on a whole proof: the sole `chat_style.<slot>` row names today's
/// style, its start is the seat's current launch, and that start's tool still
/// runs in `pane`. Anything else, an unreadable record included, is false and
/// the footer keeps the style line.
fn seat_holds_style(meta_dir: &Path, slot: &str, server: &ServerId, pane: &str) -> bool {
    let Ok(rows) = meta::read_bytes(meta_dir) else {
        return false;
    };
    let Some((style, start)) = meta::chat_style_proof(&rows, slot) else {
        return false;
    };
    style == chat_style_fingerprint()
        && meta::sole_value(&rows, &format!("launch_id.{slot}")) == Some(start.launch_id.as_bytes())
        && same_start(start.pid, &start.identity)
        && runs_in_pane(server, pane, start.pid)
}

/// [`CHAT_REPLY_STYLE`] as `chat_style.<slot>` names it: its SHA-256 in
/// lowercase hex, so any change to the text ends every earlier proof.
#[must_use]
pub(crate) fn chat_style_fingerprint() -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    ring::digest::digest(&ring::digest::SHA256, CHAT_REPLY_STYLE.as_bytes())
        .as_ref()
        .iter()
        .flat_map(|byte| [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 0x0f)]])
        .map(char::from)
        .collect()
}

/// Whether process `pid` is still the one `identity` was read from.
fn same_start(pid: u32, identity: &str) -> bool {
    matches!(
        transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid)),
        Some((true, printed))
            if crate::procs::start_identity(&printed).as_deref() == Some(identity)
    )
}

/// Whether process `pid` is the root of `pane` or runs beneath it.
fn runs_in_pane(server: &ServerId, pane: &str, pid: u32) -> bool {
    let Some(root) = transport::observe_pane_probe(server, pane).and_then(|probe| probe.pid) else {
        return false;
    };
    root == pid
        || crate::procs::snapshot().is_some_and(|table| {
            crate::procs::lineage(&table, root, pid) == crate::procs::Lineage::Under
        })
}

/// The longest text a waiting owner ask `id` with `body` can reach the pane of
/// seat `target` as, when [`run_carried`] carries it from the console of
/// session `dir` (own session `own_session`): the provenance line, the composed
/// ask and its reply footer with the chat style line, which the delivery to a
/// proven seat leaves out. A steer measures its length before any claim.
pub(crate) fn waiting_ask_framed(
    dir: &Path,
    own_session: &str,
    target: &str,
    id: &str,
    body: &str,
) -> String {
    let kind = Kind::Ask;
    let reply = reply_footer_command(dir, own_session, target, id, kind.reply_label());
    let rendered = display_sender(CONSOLE_SINK);
    let message = compose(kind, id, rendered, body, &reply);
    crate::provenance::first_line(&crate::provenance::peer(rendered), &message)
}

/// What a relay adds to [`run`]: the origin its opening records and the slot
/// its receipt lands in. Left `None`, the slot means the delivery never began.
#[derive(Default)]
pub(crate) struct Extra<'a> {
    /// The relay this ask carries: its sections frame the message, and its
    /// keys are recorded on the opening.
    pub(crate) relay: Option<&'a RelayStamp>,
    /// Set to [`Receipt::Uncertain`] as the delivery begins, then to what its
    /// typed result says; an I/O error in between keeps it uncertain.
    pub(crate) receipt: Option<&'a mut Option<Receipt>>,
    /// Set to a failed delivery's [`Failed`]; left `None` while no delivery
    /// failed.
    pub(crate) failed: Option<&'a mut Option<Failed>>,
    /// The proved orchestrator seat's dispatch: it admits a target in another
    /// session without the flag, and is bound to the resolved target and
    /// requested before the delivery.
    pub(crate) seat: Option<&'a mut Dispatch>,
    /// A confirmed console redirect's destination.
    pub(crate) role: Option<RolePin<'a>>,
    /// The ingress label the opening records as `origin` ([`WEB_ORIGIN`]).
    pub(crate) origin: Option<&'static str>,
    pub(crate) forwarded: bool,
    /// Display context only. The opening and owner proof use the original body.
    pub(crate) telegram_quote: Option<&'a str>,
    /// The `ask` or `review` helper itself asks, so [`record_told`] advises.
    pub(crate) direct: bool,
    /// Set to what the carry wrote when it returned before any delivery
    /// began: a usage, a refusal of the words or of the route, or a queued
    /// seat the route no longer names. Left `None` otherwise.
    pub(crate) before: Option<&'a mut Option<String>>,
}

/// The extra keys an opening records: the relay's, then the `origin` label.
fn opening_keys<'a>(
    relay: Option<&'a RelayStamp>,
    origin: Option<&'static str>,
) -> Vec<(&'static str, &'a str)> {
    let mut keys = relay.map(RelayStamp::keys).unwrap_or_default();
    if let Some(label) = origin {
        keys.push(("origin", label));
    }
    keys
}

/// What a carry that must name its seat's launch adds to [`run_with`]: the
/// expected seat [`deliver_expected`] proves before any input, and a step run
/// after the input and before the opening is recorded, whose error ends the
/// run there with nothing recorded.
pub(crate) struct Carried<'a> {
    /// The seat's slot and exact launch token, or none.
    pub(crate) expect: Expectation<'a>,
    /// Run once the delivery returned, before its opening is recorded.
    pub(crate) after_carry: Option<&'a mut dyn FnMut() -> io::Result<()>>,
    /// A waiting line's seat as its Send bound it: the route must still name
    /// it before any lock, and every admission and re-proof must still prove
    /// it. [`run_carried`] delivers it under
    /// [`crate::deliver::Policy::QUEUED`], [`run_attended`] attended.
    pub(crate) queued: Option<&'a Bound>,
    /// The steer a waiting line's queue chose for its busy seat: the queued
    /// delivery of [`Carried::queued`] then steers the running turn
    /// ([`AddressGuard::steered`]); an attended one never does.
    pub(crate) steering: Option<Steering<'a>>,
    /// The caller's own proof of the seat that the route resolved.
    pub(crate) exact: Option<Exact<'a>>,
}

/// The one waiting copy of a console line: retired before a steer's paste, put
/// back when the attempt withdraws before it.
pub(crate) trait Custody {
    /// Retire the copy.
    fn release(&mut self) -> Result<(), String>;
    /// Put the copy back for the same id.
    fn restore(&mut self) -> Result<(), String>;
}

/// Where a steered line comes from: a console line with its one waiting copy,
/// or the web, whose claim holds no text to retire.
pub(crate) enum Origin<'c> {
    Console(&'c mut dyn Custody),
    Web,
}

/// What a steer carries beside its request: the digest its marker names,
/// where the line comes from, and what runs once the Enter is sent, before the
/// first receipt read (`false` stops the attempt there: the marker stays live).
pub(crate) struct Steering<'c> {
    pub(crate) digest: String,
    pub(crate) origin: Origin<'c>,
    pub(crate) receipt_wait: Option<&'c mut dyn FnMut() -> bool>,
}

impl<'c> Steering<'c> {
    /// The same steering for the shorter borrow of the guard that carries it
    /// ([`AddressGuard::steered`]).
    fn within<'s>(self) -> Steering<'s>
    where
        'c: 's,
    {
        let mut within = Steering {
            digest: self.digest,
            origin: Origin::Web,
            receipt_wait: None,
        };
        if let Origin::Console(copy) = self.origin {
            within.origin = Origin::Console(copy);
        }
        if let Some(wait) = self.receipt_wait {
            within.receipt_wait = Some(wait);
        }
        within
    }
}

/// A waiting line's bound seat, and how its delivery runs: unattended under
/// [`crate::deliver::Policy::QUEUED`], or, for a direct line's one carry,
/// attended under [`crate::deliver::Policy::DIRECT`]. Either goes to the
/// bound seat or to none.
pub(crate) struct Pinned<'a> {
    bound: &'a Bound,
    attended: bool,
    steering: Option<Steering<'a>>,
}

impl Default for Carried<'_> {
    fn default() -> Self {
        Self {
            expect: Ok(None),
            after_carry: None,
            queued: None,
            steering: None,
            exact: None,
        }
    }
}

/// The seat a queued ask was sent to, proven when the human sent it. Every
/// later attempt goes to this seat or to none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bound {
    /// The tmux server the pane is on.
    pub(crate) server: ServerId,
    /// The pane's physical tmux session.
    pub(crate) session: crate::tmux::SessionIdentity,
    /// The pane.
    pub(crate) pane: String,
    /// The seat's slot.
    pub(crate) slot: String,
    /// The seat's agent name.
    pub(crate) name: String,
    /// The seat's launch token; empty for a legacy seat with none.
    pub(crate) launch: String,
}

impl Bound {
    /// The field of a fresh route that no longer names this seat, as
    /// `(field, now)`; `None` while the route still names it.
    fn moved(&self, resolved: &Resolved, server: &ServerId) -> Option<(&'static str, String)> {
        if *server != self.server {
            return Some(("server", "another tmux server".to_owned()));
        }
        [
            ("pane", &self.pane, &resolved.pane),
            ("slot", &self.slot, &resolved.slot),
            ("name", &self.name, &resolved.agent),
        ]
        .into_iter()
        .find(|(_, bound, now)| bound != now)
        .map(|(field, _, now)| (field, now.clone()))
    }

    /// The seat the guard must still admit.
    fn seat(&self) -> Seat {
        Seat {
            slot: self.slot.clone(),
            name: self.name.clone(),
            launch: self.launch.clone(),
        }
    }
}

/// Bind an ask's target seat as a carry would prove it now: the carry's
/// word, target and route refusals, then one guard admission whose seat must
/// be the one the route named.
///
/// # Errors
///
/// The usage, the words, a target that is no pane, the route's refusal (its
/// cross-session boundary included), the admission's refusal, or a pane whose
/// seat, name or tmux session cannot be bound.
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "the console's Send binds with it in the next slice"
    )
)]
pub(crate) fn bind_ask(
    dir: &Path,
    own_session: &str,
    sender: &Sender,
    tail: &[String],
) -> Result<Bound, String> {
    let parsed = parse(tail).map_err(|_| Kind::Ask.usage().trim_end().to_owned())?;
    let mut said = Vec::new();
    let said_text = |said: &[u8]| String::from_utf8_lossy(said).trim_end().to_owned();
    if refused_words(Kind::Ask.action(), &parsed, &mut said)
        .map_err(|why| why.to_string())?
        .is_some()
    {
        return Err(said_text(&said));
    }
    if is_external(&parsed.target) {
        return Err(format!(
            "{} cannot be queued: it names no agent pane",
            parsed.target
        ));
    }
    let route = admitted_route(
        Kind::Ask,
        dir,
        &parsed,
        sender,
        own_session,
        Timestamp::now(),
        (None, false),
        &mut said,
    )
    .map_err(|why| why.to_string())?;
    let Ok((resolved, server, _)) = route else {
        return Err(said_text(&said));
    };
    let stamp = admit_agent_address(dir, &server, &resolved, address_mode(&sender.display))
        .map(|guard| (guard.stamp.0.clone(), guard.stamp.2.clone()))
        .map_err(|why| why.reason().to_owned())?;
    let (Some(session), Some(seat)) = stamp else {
        return Err(format!(
            "target pane {} could not be bound: it carries no seat or no readable tmux session",
            resolved.pane
        ));
    };
    // The proof must name the seat the route named, as every later attempt's
    // route check requires.
    if (&seat.slot, &seat.name) != (&resolved.slot, &resolved.agent) {
        return Err(format!(
            "seat {} ({}) could not be bound: pane {} holds {} ({})",
            resolved.agent, resolved.slot, resolved.pane, seat.name, seat.slot
        ));
    }
    Ok(Bound {
        server: server.clone(),
        session,
        pane: resolved.pane,
        slot: seat.slot,
        name: seat.name,
        launch: seat.launch,
    })
}

/// [`run`] with a relay's [`Extra`].
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
pub(crate) fn run_with(
    kind: Kind,
    dir: &Path,
    tail: &[String],
    sender: Option<&Sender>,
    own_session: &str,
    now: Timestamp,
    entropy: u64,
    defer: std::time::Duration,
    extra: Extra<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    run_carried(
        kind,
        dir,
        tail,
        sender,
        own_session,
        now,
        entropy,
        defer,
        extra,
        Carried::default(),
        out,
        err,
    )
}

/// [`run_with`], its delivery narrowed by [`Carried::expect`] and its opening
/// preceded by [`Carried::after_carry`]; a [`Carried::queued`] seat is
/// delivered unattended.
///
/// # Errors
///
/// A failure to write `out` or `err`, or the error `after_carry` returned.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
pub(crate) fn run_carried(
    kind: Kind,
    dir: &Path,
    tail: &[String],
    sender: Option<&Sender>,
    own_session: &str,
    now: Timestamp,
    entropy: u64,
    defer: std::time::Duration,
    extra: Extra<'_>,
    carried: Carried<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (stamp, carried) = ((now, entropy), (carried, false));
    run_pinned(
        kind,
        dir,
        tail,
        sender,
        own_session,
        stamp,
        defer,
        extra,
        carried,
        out,
        err,
    )
}

/// [`run_carried`] for a direct line's one carry: the [`Carried::queued`]
/// seat its Send bound is proven exactly as for a queued ask, and the
/// delivery runs attended, under [`crate::deliver::Policy::DIRECT`].
///
/// # Errors
///
/// A failure to write `out` or `err`, or the error `after_carry` returned.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
pub(crate) fn run_attended(
    kind: Kind,
    dir: &Path,
    tail: &[String],
    sender: Option<&Sender>,
    own_session: &str,
    now: Timestamp,
    entropy: u64,
    defer: std::time::Duration,
    extra: Extra<'_>,
    carried: Carried<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (stamp, carried) = ((now, entropy), (carried, true));
    run_pinned(
        kind,
        dir,
        tail,
        sender,
        own_session,
        stamp,
        defer,
        extra,
        carried,
        out,
        err,
    )
}

/// [`run_carried`] and [`run_attended`]: `attended` says how a
/// [`Carried::queued`] seat is delivered.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the frozen helper's inputs, spelled out rather than bundled; one carry's ordered gates, each return where its gate is"
)]
fn run_pinned(
    kind: Kind,
    dir: &Path,
    tail: &[String],
    sender: Option<&Sender>,
    own_session: &str,
    (now, entropy): (Timestamp, u64),
    defer: std::time::Duration,
    extra: Extra<'_>,
    (
        Carried {
            expect,
            after_carry,
            queued,
            steering,
            exact,
        },
        attended,
    ): (Carried<'_>, bool),
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let _scope = store::binding::begin(dir);
    let queued = queued.map(|bound| Pinned {
        bound,
        attended,
        steering,
    });
    let action = kind.action();
    // What the carry says before any delivery begins is kept: an explicit
    // return there leaves it in `extra.before`.
    let mut early = Kept {
        err: &mut *err,
        kept: Vec::new(),
    };
    let Ok(parsed) = parse(tail) else {
        write!(early, "{}", kind.usage())?;
        return Ok(returned_before(extra.before, &early, EXIT_USAGE));
    };
    if let Some(code) = refused_words(action, &parsed, &mut early)? {
        return Ok(returned_before(extra.before, &early, code));
    }
    let Some(sender) = sender else {
        pin_route(dir, "", own_session, &parsed.target);
        refuse_missing_sender(dir, own_session, action, &parsed.target, &mut early)?;
        return Ok(returned_before(extra.before, &early, EXIT_FAILED));
    };
    let req_id = request_id(kind.id_prefix(), now, entropy);
    if is_external(&parsed.target) {
        let code = record_external_opening(
            kind,
            dir,
            sender,
            &parsed,
            own_session,
            now,
            &req_id,
            &mut early,
        )?;
        return opened(out, &req_id, code);
    }
    let caller_session = sender_session(sender, own_session);
    pin_route(dir, caller_session, own_session, &parsed.target);
    let caller_id = routing_id(dir, &sender.slot, caller_session, own_session);
    let caller_dir = target_meta_dir(dir, caller_session, own_session);
    let mut actor_launch = launch_id_at(&caller_dir, &sender.slot, &caller_id);
    let (mut seat, receipt, failed, role) = (extra.seat, extra.receipt, extra.failed, extra.role);
    let (resolved, server, cross_session) = match admitted_route(
        kind,
        dir,
        &parsed,
        sender,
        own_session,
        now,
        (seat.as_deref_mut(), extra.direct),
        &mut early,
    )? {
        Ok(route) => route,
        Err(code) => return Ok(returned_before(extra.before, &early, code)),
    };
    // A waiting line goes to the seat its Send bound or to none: a route that
    // names anything else refuses here, before any lock or input.
    if let Some(pinned) = &queued
        && let Some(moved) = route_moved(
            dir,
            &sender.display,
            pinned.bound,
            (&resolved, &server),
            &mut early,
        )?
    {
        if let Some(slot) = failed {
            *slot = Some(moved);
        }
        return Ok(returned_before(extra.before, &early, EXIT_FAILED));
    }
    let Kept { err, .. } = early;
    let target_name = display_target(&parsed.target, &resolved);
    let target_session = resolved.session.as_str();
    let meta_dir = target_meta_dir(dir, target_session, own_session);
    // Only the two participants record a cross-session request. A third
    // helper must point each reader to their own copy.
    let (reply_dir, reply_in, check_in) = if extra.direct
        && cross_session
        && own_session != caller_session
        && own_session != target_session
    {
        (meta_dir.as_path(), target_session, caller_session)
    } else {
        (dir, own_session, own_session)
    };
    let label = kind.reply_label();
    let reply_cmd = reply_footer_command(reply_dir, reply_in, &target_name, &req_id, label);
    // Only a chat ask's footer has a line the seat's context can stand for.
    let style_in_context = extra.relay.is_none()
        && display_sender(&sender.display) == CONSOLE_DISPLAY
        && seat_holds_style(&meta_dir, &resolved.slot, &server, &resolved.pane);
    // Rendered, not stored: the composed line and the envelope name the DISPLAY
    // sender, so a console ask reads as the human's; the event below keeps the
    // stored form.
    let qualified = qualified_sender(&sender.display, &sender.session, &resolved.session);
    let (rendered, message) = framed_ask(
        kind,
        (extra.relay, extra.telegram_quote),
        qualified.as_deref().unwrap_or(&sender.display),
        &req_id,
        &parsed,
        &reply_cmd,
        style_in_context,
    );
    // The action and ref name the recovery file the body store writes; the
    // envelope names the same verified DISPLAY sender the composed message
    // does, so a request cannot be framed as coming from someone else.
    let request = crate::deliver::Request {
        dir,
        server: &server,
        pane: &resolved.pane,
        logged_target: &target_name,
        target_session: &resolved.session,
        pane_slot: &resolved.slot,
        own_session,
        action,
        reference: &req_id,
        actor: rendered,
        body: &message,
        shape: crate::deliver::Shape::Send,
        defer,
        composed: crate::tool::Composed::NONE,
    };
    // The target's session id is pinned as admitted, BEFORE the paste: a
    // rename during delivery must not move the request to whatever the name
    // means afterwards.
    let target_id = routing_id(dir, &resolved.slot, &resolved.session, own_session);
    let mut target_launch = launch_id_at(&meta_dir, &resolved.slot, &target_id);
    // The target lock the delivery takes stays held here, through the carry
    // and both journal appends: on a normal publication no holder of it can
    // see the seat owing nothing while a delivered ask is not yet recorded. A
    // carry that aborts or a failed append leaves the ask unpublished. Every
    // return drops the lock.
    let fence = Fence::new(None);
    let (delivery, outcome) = across_cut(&server, &resolved.pane, &meta_dir, || {
        deliver_receipted_with(
            &request,
            (receipt, failed),
            seat,
            Pins { role, exact },
            (expect, queued),
            Some(&fence),
            err,
        )
    });
    let delivery = carry_on(delivery, after_carry)?;
    keep_launch(&mut actor_launch, &caller_dir, &sender.slot, &caller_id);
    keep_launch(&mut target_launch, &meta_dir, &resolved.slot, &target_id);
    let fields = stamp_target(
        &EventFields {
            actor_session_id: &caller_id,
            target_session_id: &target_id,
            ..EventFields::new(
                now,
                &sender.display,
                action,
                &target_name,
                &req_id,
                &sender.slot,
                caller_session,
                &resolved.slot,
                &resolved.session,
                &parsed.body,
                "",
            )
        },
        &outcome,
    );
    let cross = cross_session.then_some(CrossSession {
        caller: caller_session,
        target: &resolved.session,
    });
    let mut relay_keys = opening_keys(extra.relay, extra.origin);
    if extra.forwarded {
        relay_keys.push(("forwarded", "telegram"));
    }
    // `mine` matches on the slot, which an override asker's row does not have.
    let check = if sender.slot.is_empty() {
        "requests all"
    } else {
        "requests mine"
    };
    let told = extra.direct.then_some((check_in, check));
    let launches = Some((actor_launch.as_str(), target_launch.as_str()));
    let keys = relay_keys.as_slice();
    let record = |delivery, err: &mut Vec<u8>| {
        record_tracked_delivery_with_launches(dir, &fields, delivery, cross, launches, keys, err)
    };
    let receipt = Receipt::of(&delivery, false);
    let code = record_told(
        told,
        (action, &req_id, &target_name),
        receipt,
        delivery,
        record,
        err,
    )?;
    drop(fence);
    opened(out, &req_id, code)
}

/// [`deliver_receipted_with`] for no queued seat.
#[cfg(test)]
fn deliver_receipted(
    request: &crate::deliver::Request<'_>,
    receipt: Option<&mut Option<Receipt>>,
    failed: Option<&mut Option<Failed>>,
    seat: Option<&mut Dispatch>,
    role: Option<RolePin<'_>>,
    expect: Expectation<'_>,
    err: &mut impl Write,
) -> io::Result<Result<crate::deliver::Delivered, crate::deliver::Failure>> {
    let pins = Pins { role, exact: None };
    deliver_receipted_with(
        request,
        (receipt, failed),
        seat,
        pins,
        (expect, None),
        None,
        err,
    )
}

/// [`deliver_request`], leaving in `receipt` what became of the input:
/// uncertain once delivery begins, then what the typed result says. A failed
/// delivery leaves in `failed` what it names and exactly what it wrote; for
/// an address refusal, [`Refused::changed`] says whether the seat `queued`
/// bound, or the expected one, itself refused. A tracked opening's `fence`
/// keeps the target lock the delivery takes.
fn deliver_receipted_with(
    request: &crate::deliver::Request<'_>,
    (receipt, mut failed): (Option<&mut Option<Receipt>>, Option<&mut Option<Failed>>),
    seat: Option<&mut Dispatch>,
    pins: Pins<'_>,
    (expect, queued): (Expectation<'_>, Option<Pinned<'_>>),
    fence: Option<&Fence>,
    err: &mut impl Write,
) -> io::Result<Result<crate::deliver::Delivered, crate::deliver::Failure>> {
    let mut lost = false;
    let delivery = keep_failed(failed.as_deref_mut(), err, |err| {
        let Some(slot) = receipt else {
            let (delivery, refused) =
                deliver_request_with(request, seat, pins, expect, queued, fence, err)?;
            lost = refused;
            return Ok(delivery);
        };
        *slot = Some(Receipt::Uncertain);
        let (delivery, refused) =
            deliver_request_with(request, seat, pins, expect, queued, fence, err)?;
        lost = refused;
        *slot = Some(Receipt::of(&delivery, pins.role.is_some()));
        Ok(delivery)
    })?;
    if let Some(Some(Failed {
        refused: Some(refusal),
        ..
    })) = failed
    {
        refusal.changed = lost;
    }
    Ok(delivery)
}

/// The refusal of a queued ask whose fresh route no longer names the seat
/// its Send bound: one `refused` row before any lock or input, and the failure
/// as a proven change, saying the field that moved. `None` while the route
/// still names that seat.
fn route_moved<W: Write>(
    dir: &Path,
    actor: &str,
    bound: &Bound,
    (resolved, server): (&Resolved, &ServerId),
    early: &mut Kept<'_, W>,
) -> io::Result<Option<Failed>> {
    let Some((field, value)) = bound.moved(resolved, server) else {
        return Ok(None);
    };
    let words = Refusal::Seat(format!(
        "seat {} ({}) changed since the message was queued: its {field} is now {value}",
        bound.name, bound.slot
    ));
    let start = early.kept.len();
    refuse_as(dir, actor, &words, Stage::BeforeInput, early)?;
    let said = early.kept.get(start..).unwrap_or_default();
    Ok(Some(Failed {
        fault: Fault::Class(ReasonClass::TargetMissing),
        said: String::from_utf8_lossy(said).into_owned(),
        wait: None,
        refused: Some(Refused {
            stage: Stage::BeforeInput,
            changed: true,
        }),
    }))
}

/// `code`, for a carry that returned before any delivery began, leaving in
/// `before` what it had written by then.
fn returned_before<W: Write>(
    before: Option<&mut Option<String>>,
    early: &Kept<'_, W>,
    code: u8,
) -> u8 {
    if let Some(slot) = before {
        *slot = Some(String::from_utf8_lossy(&early.kept).into_owned());
    }
    code
}

/// `delivery`, once `after_carry`, when given, has run: its error wins.
fn carry_on<T>(
    delivery: io::Result<T>,
    after_carry: Option<&mut dyn FnMut() -> io::Result<()>>,
) -> io::Result<T> {
    let delivery = delivery?;
    if let Some(step) = after_carry {
        step()?;
    }
    Ok(delivery)
}

/// The asker's handle on what it opened: on exit 0 the request is recorded,
/// so pending (an unconfirmed paste included), and its id alone is the one
/// line on `out`. Any other exit prints nothing there.
fn opened(out: &mut impl Write, req_id: &str, code: u8) -> io::Result<u8> {
    if code == 0 {
        writeln!(out, "{req_id}")?;
    }
    Ok(code)
}

/// The facts a refusal before the paste owes a direct helper's sender.
pub(crate) const NOT_PASTED: &str = "ae: Nothing pasted. ae queued nothing.";

/// `record` the `delivery` of `action` `what`, which earned `receipt`, then
/// end a direct helper's stderr with what its sender may do next (#213).
/// `direct` is the session whose journal took the record and the helper call
/// that shows it. `None` is any other caller, which reads what `record` wrote.
pub(crate) fn record_told<D, F: FailedFault>(
    direct: Option<(&str, &str)>,
    (action, what, name): (&str, &str, &str),
    receipt: Receipt,
    delivery: Result<D, F>,
    record: impl FnOnce(Result<D, F>, &mut Vec<u8>) -> io::Result<u8>,
    err: &mut impl Write,
) -> io::Result<u8> {
    let reached = delivery.as_ref().err().and_then(F::may_have_reached);
    let staged = reached == Some(Stage::Entered);
    let landed = delivery.is_ok() || staged || reached == Some(Stage::Pasted);
    let mut said = Vec::new();
    let code = record(delivery, &mut said)?;
    let waits = matches!(receipt, Receipt::Queued | Receipt::Held);
    if landed && code == 0 && waits && matches!(action, "ask" | "review") {
        writeln!(err, "ae: {action} {what} queued. {}", receipt.advice(name))?;
    }
    let quiet = !landed || ((waits || receipt == Receipt::Sent) && code == 0);
    // On exit 0 an uncertain paste's `said` is the advice replaced below.
    if direct.is_none() || quiet || code != 0 {
        err.write_all(&said)?;
    }
    let Some((session, check)) = direct.filter(|_| !quiet) else {
        if direct.is_some() && reached == Some(Stage::BeforeInput) && said.is_empty() {
            writeln!(err, "{NOT_PASTED}")?;
        }
        return Ok(code);
    };
    let status = match (code, staged, action) {
        (0, true, "send") => "recorded as unconfirmed",
        // The unconfirmed answer closes its request, so its row reads replied.
        (0, true, "reply") => "recorded as pending, its request closed and its receipt unknown",
        (0, true, _) => "recorded as pending",
        (0, false, _) => "recorded, its submit unknown",
        _ => "not recorded in full",
    };
    let home = crate::words::shell_quote(&format!("@{session}"));
    writeln!(
        err,
        "ae: {action} {what} {status}. It may have landed. ae will not retry it. Do not resend. Check: ae {home} {check}"
    )?;
    Ok(code)
}

/// Record the event for a tracked delivery, including a delivery whose submit
/// was not confirmed after its body was pasted. For replies, this intentionally
/// closes the request on an unconfirmed paste because leaving it pending invites
/// a duplicate literal retry; the marker and notice preserve the uncertainty.
pub(crate) fn record_tracked_delivery(
    dir: &Path,
    fields: &EventFields<'_>,
    delivery: Result<crate::deliver::Delivered, crate::deliver::Failure>,
    cross_session: Option<CrossSession<'_>>,
    err: &mut impl Write,
) -> io::Result<u8> {
    record_tracked_delivery_with_launches(dir, fields, delivery, cross_session, None, &[], err)
}

fn record_tracked_delivery_with_launches(
    dir: &Path,
    fields: &EventFields<'_>,
    delivery: Result<crate::deliver::Delivered, crate::deliver::Failure>,
    cross_session: Option<CrossSession<'_>>,
    launches: Option<(&str, &str)>,
    extra: &[(&'static str, &str)],
    err: &mut impl Write,
) -> io::Result<u8> {
    let action = fields.action;
    let req_id = fields.reference;
    let target_name = fields.target;
    let (body_file, verification, unconfirmed) = match delivery {
        Ok(delivered) => (delivered.body_file, delivered.verification, false),
        Err(crate::deliver::Failure::Unconfirmed {
            body_file,
            notice: false,
            ..
        }) => (
            body_file,
            crate::deliver::DeliveryVerification::Verified,
            true,
        ),
        Err(crate::deliver::Failure::Abandoned { held }) => {
            // The one pre-paste refusal with a deferral behind it: it records
            // the diagnostic, naming which half held.
            return record_abandoned_delivery(dir, fields, held, err);
        }
        Err(crate::deliver::Failure::Unconfirmed {
            body_file,
            notice: true,
            ..
        }) => {
            // A pointer ae pasted but could not prove on screen was never
            // submitted: durably NOT delivered, never a pending request.
            let named = EventFields {
                body_file: &body_file,
                ..*fields
            };
            return record_refusal(dir, &named, NOTICE_UNPROVEN, (launches, extra), err);
        }
        Err(failure) => {
            let Some(body_file) = failure.held_body() else {
                // Other refusals already reported the recovery path.
                return Ok(EXIT_FAILED);
            };
            let named = EventFields {
                body_file,
                ..*fields
            };
            return record_held(dir, &named, cross_session, launches, extra, err);
        }
    };
    let fields = EventFields {
        body_file: &body_file,
        ..*fields
    };
    let summary = unconfirmed.then(|| unconfirmed_summary(fields.summary));
    let line = render_event_line(
        &EventFields {
            summary: summary.as_deref().unwrap_or(fields.summary),
            ..fields
        },
        cross_session.is_some(),
        verification.unverifiable_marker(),
        launches,
        extra,
    );
    if let Err(why) = append_delivery_event(dir, &line, cross_session) {
        let outcome = if unconfirmed { "pasted" } else { "delivered" };
        let advice = if matches!(action, "ask" | "review") {
            ". No answer can be matched. Do not ask again."
        } else {
            ""
        };
        writeln!(
            err,
            "ae: {action} {req_id} was {outcome} to {target_name} but its event was not emitted: {why}{advice}"
        )?;
        return Ok(EXIT_FAILED);
    }
    if unconfirmed {
        writeln!(
            err,
            "ae: {action} {req_id} recorded as pending; look at the pane first; re-send only if the text is not there."
        )?;
    }
    Ok(0)
}

/// A typed journal marker. A sender can put the same words in a summary.
pub(crate) const PASTE_HELD: &str = "paste-held";
pub(crate) const HELD_ACTION: &str = "delivery-held";

/// Recover the action and its original summary without treating the row
/// as a delivery. Repeating callers must consume the reservation once.
pub(crate) fn reserved_action(event: &crate::events::Event) -> (&str, Option<&str>) {
    if event.action == HELD_ACTION
        && let Some((action, summary)) = event
            .summary
            .as_deref()
            .and_then(|line| line.strip_prefix("[paste-held] "))
            .and_then(|rest| rest.split_once(' '))
    {
        return (action, Some(summary));
    }
    (&event.action, event.summary.as_deref())
}

/// A held question is still open. A held answer cannot close it, and
/// a held notice cannot earn the success action that drives recovery.
pub(crate) fn record_held(
    dir: &Path,
    fields: &EventFields<'_>,
    cross: Option<CrossSession<'_>>,
    launches: Option<(&str, &str)>,
    extra: &[(&'static str, &str)],
    err: &mut impl Write,
) -> io::Result<u8> {
    let action = fields.action;
    let req_id = fields.reference;
    let summary = format!("[paste-held] {action} {}", fields.summary);
    let held = EventFields {
        action: if matches!(action, "ask" | "review") {
            action
        } else {
            HELD_ACTION
        },
        summary: &summary,
        ..*fields
    };
    let line = render_event_line(&held, cross.is_some(), Some(PASTE_HELD), launches, extra);
    if let Err(why) = append_delivery_event(dir, &line, cross) {
        writeln!(
            err,
            "ae: could not record the held {action} {req_id}: {why}"
        )?;
    } else if !req_id.is_empty() {
        writeln!(err, "ae: {action} {req_id} recorded with its paste held.")?;
    }
    Ok(EXIT_FAILED)
}

/// The diagnostic action an abandoned delivery records. The deferral names
/// WHICH half held, so the journal carries what the operator line said.
/// Never a success action: `requests`, the pending scan and `ref_meaning`
/// all ignore it, so no request opens, closes, or is withdrawn by it — even
/// though the record carries the attempt's own reference.
pub const ABANDONED_ACTION: &str = "delivery-abandoned";

/// The receipt of one paste ae did not see submitted, written to the SEAT's
/// journal by the delivery itself under its send lock
/// ([`crate::events::PasteReceipt`]). A diagnostic ([`is_paste_diagnostic`]).
pub const RECEIPT_ACTION: &str = "paste-receipt";

/// What one `resubmit` writes: the attempt that spends a receipt, then what the
/// composer read after its Enter. A diagnostic ([`is_paste_diagnostic`]).
pub const RESUBMIT_ACTION: &str = "resubmit";

/// Diagnostics about a paste ae did not see submitted. They cannot open,
/// close or withdraw a request, end a quiet state or count as news to a seat.
#[must_use]
pub fn is_paste_diagnostic(action: &str) -> bool {
    matches!(action, RECEIPT_ACTION | RESUBMIT_ACTION | HELD_ACTION)
}

/// The row a busy steer writes into its session's journal BEFORE its paste,
/// as [`CONSOLE_SINK`] with the console's id as its reference: the summary is
/// `steer <attempt> <digest>`, the attempt 8 lowercase hex and the digest the
/// SHA-256 lowercase hex of the waiting record's bytes, and the origin is
/// [`WEB_ORIGIN`] when the web carried the line. It opens, closes and
/// withdraws no request; [`steer_states`] is its one reader.
pub const STEER_INPUT_ACTION: &str = "steer-input";

/// The row a steer writes when it gave its line back before invoking the
/// paste: `steer <attempt>` names the one attempt it withdraws.
pub const STEER_WITHDRAWN_ACTION: &str = "steer-withdrawn";

/// The row an explicit close of a paused steer writes: it ends the paused
/// row and frees no record.
pub const STEER_CLOSED_ACTION: &str = "steer-closed";

/// Where one id's busy steer stands ([`SteerState`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SteerPhase {
    /// No steer row: the ordinary read-back decides.
    #[default]
    None,
    /// The named attempt's marker stands, neither withdrawn nor verified:
    /// its paste may have landed.
    Live(String),
    /// The last attempt was withdrawn before its paste: nothing was typed.
    Withdrawn,
    /// A verified opening followed a live marker.
    Sent,
    /// An explicit close followed a live or a conflicting marker.
    Closed,
    /// A marker no fold can place: a second attempt over a live, sent or
    /// closed one, or a marker that does not parse. Held for good.
    Conflict,
}

/// One id's steer rows folded in journal order ([`steer_states`]): a new
/// attempt only from [`SteerPhase::None`] or [`SteerPhase::Withdrawn`], a
/// withdrawal only of the live attempt it names, and every marker's digest
/// kept until a withdrawal frees the id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteerState {
    pub phase: SteerPhase,
    /// The digests of every marker since the id was last free.
    pub digests: Vec<String>,
    /// A marker named no readable digest: every waiting record is held.
    pub any: bool,
}

impl SteerState {
    /// Whether the id shows as a paused line: its paste may have landed and
    /// nothing says it did.
    #[must_use]
    pub fn pauses(&self) -> bool {
        matches!(self.phase, SteerPhase::Live(_) | SteerPhase::Conflict)
    }

    /// Whether a waiting record whose bytes hash to `digest` is never offered
    /// for editing: every phase but a free one holds its markers' records.
    #[must_use]
    pub fn holds(&self, digest: &str) -> bool {
        !matches!(self.phase, SteerPhase::None | SteerPhase::Withdrawn)
            && (self.any || self.digests.iter().any(|held| held == digest))
    }

    fn fold(&mut self, event: &crate::events::Event) {
        let summary = event.summary.as_deref().unwrap_or_default();
        let words: Vec<&str> = summary.split(' ').collect();
        match event.action.as_str() {
            STEER_INPUT_ACTION => {
                let marker = match words.as_slice() {
                    ["steer", attempt, digest]
                        if lower_hex(attempt, 8) && lower_hex(digest, 64) =>
                    {
                        Some((*attempt, *digest))
                    }
                    _ => None,
                };
                let free = matches!(self.phase, SteerPhase::None | SteerPhase::Withdrawn);
                match (free, marker) {
                    (true, Some((attempt, digest))) => {
                        self.phase = SteerPhase::Live(attempt.to_owned());
                        self.digests = vec![digest.to_owned()];
                    }
                    (_, Some((_, digest))) => {
                        self.phase = SteerPhase::Conflict;
                        self.digests.push(digest.to_owned());
                    }
                    (_, None) => {
                        self.phase = SteerPhase::Conflict;
                        self.any = true;
                    }
                }
            }
            STEER_WITHDRAWN_ACTION => {
                let withdraws = matches!(
                    (&self.phase, words.as_slice()),
                    (SteerPhase::Live(live), ["steer", attempt]) if live == attempt
                );
                if withdraws {
                    self.phase = SteerPhase::Withdrawn;
                    self.digests.clear();
                }
            }
            STEER_CLOSED_ACTION => {
                if self.pauses() {
                    self.phase = SteerPhase::Closed;
                }
            }
            _ => {
                if matches!(self.phase, SteerPhase::Live(_)) {
                    self.phase = SteerPhase::Sent;
                }
            }
        }
    }
}

/// Whether `word` is exactly `len` lowercase hex digits.
fn lower_hex(word: &str, len: usize) -> bool {
    word.len() == len && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whose steer rows a read folds ([`steer_states`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerOrigin {
    /// Rows with no `origin` member: the console's own.
    Console,
    /// Rows whose one `origin` member is exactly [`WEB_ORIGIN`].
    Web,
}

/// Every steer of one origin in a journal ([`steer_states`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteerStates {
    /// Each id's steer, folded in journal order.
    pub states: std::collections::BTreeMap<String, SteerState>,
    /// A marker of this origin named no id: no id can say which record it
    /// holds, so every record is held.
    pub damaged: bool,
}

impl SteerStates {
    /// Whether a waiting record whose bytes hash to `digest` is never offered
    /// for editing: a damaged journal holds every record, and any id's steer
    /// holds its own ([`SteerState::holds`]).
    #[must_use]
    pub fn holds(&self, digest: &str) -> bool {
        self.damaged || self.states.values().any(|state| state.holds(digest))
    }
}

/// The console's busy steers of the journal in `dir`, read whole and
/// strictly; `None` when it cannot be read that way.
pub(crate) fn console_steers(dir: &std::path::Path) -> Option<SteerStates> {
    let source = crate::store::open(dir).events_source();
    if source.unterminated() {
        return None;
    }
    let bytes = match source.complete() {
        crate::store::SourceRead::Ready(bytes) => bytes,
        crate::store::SourceRead::Absent => Vec::new(),
        _ => return None,
    };
    let lines = std::str::from_utf8(&bytes).ok()?.lines();
    let rows: Option<Vec<_>> = lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| crate::events::Event::parse_line_with_origin(line).ok())
        .collect();
    Some(steer_states(&rows?, SteerOrigin::Console))
}

/// Every steer of `read`'s origin in `rows`, keyed by id and folded in
/// journal order. Only [`CONSOLE_SINK`] rows count, and a row's origin is its
/// STRICT member ([`crate::events::OriginMember`]), never the lenient label.
/// A verified opening of an id ([`Kind::Ask`], neither unverifiable nor
/// unconfirmed, the same origin) folds into that id's steer when it has one;
/// an id with no steer row has no entry, and its opening stays the ordinary
/// read-back's. A marker with a missing or empty id, or a marker of either read
/// whose origin member is malformed, damages the whole read; a malformed
/// opening, withdrawal or close settles and frees nothing.
#[must_use]
pub fn steer_states(
    rows: &[(crate::events::Event, crate::events::OriginMember)],
    read: SteerOrigin,
) -> SteerStates {
    use crate::events::OriginMember;
    const STEER_ROWS: [&str; 3] = [
        STEER_INPUT_ACTION,
        STEER_WITHDRAWN_ACTION,
        STEER_CLOSED_ACTION,
    ];
    let own = match read {
        SteerOrigin::Console => OriginMember::Absent,
        SteerOrigin::Web => OriginMember::Web,
    };
    let mut folded = SteerStates::default();
    for (event, member) in rows {
        if event.actor != CONSOLE_SINK {
            continue;
        }
        if *member == OriginMember::Malformed {
            folded.damaged |= event.action == STEER_INPUT_ACTION;
            continue;
        }
        if *member != own {
            continue;
        }
        let id = event.reference.as_deref().filter(|id| !id.is_empty());
        let action = event.action.as_str();
        if STEER_ROWS.contains(&action) {
            match id {
                Some(id) => folded.states.entry(id.to_owned()).or_default().fold(event),
                None if action == STEER_INPUT_ACTION => folded.damaged = true,
                None => {}
            }
        } else if action == Kind::Ask.action()
            && event.unverifiable.is_none()
            && !summary_is_unconfirmed(event.summary.as_deref())
            && let Some(state) = id.and_then(|id| folded.states.get_mut(id))
        {
            state.fold(event);
        }
    }
    folded
}

/// One steer row of console request `id` ([`STEER_INPUT_ACTION`],
/// [`STEER_WITHDRAWN_ACTION`] or [`STEER_CLOSED_ACTION`]) as [`CONSOLE_SINK`]
/// writes it: `summary` as [`steer_states`] reads it, `body_file` where the
/// text is kept, and the [`WEB_ORIGIN`] member when the web carried the line.
#[must_use]
pub(crate) fn steer_line(
    action: &str,
    id: &str,
    summary: &str,
    body_file: &str,
    web: bool,
) -> String {
    let fields = EventFields::new(
        Timestamp::now(),
        CONSOLE_SINK,
        action,
        "",
        id,
        "",
        "",
        "",
        "",
        summary,
        body_file,
    );
    let origin = [("origin", WEB_ORIGIN)];
    event_line_with(&fields, "", if web { &origin } else { &[] })
}

/// The one [`RECEIPT_ACTION`] row of `receipt`; `fields` carries who pasted
/// into which seat and the stored body.
#[must_use]
pub(crate) fn paste_receipt_line(
    fields: &EventFields<'_>,
    receipt: &crate::events::PasteReceipt,
) -> String {
    event_line_with(fields, "", &receipt.members())
}

/// One [`RESUBMIT_ACTION`] row: `outcome` of the one attempt on the receipt of
/// the stored body `paste_body`.
#[must_use]
pub(crate) fn resubmit_line(fields: &EventFields<'_>, outcome: &str, paste_body: &str) -> String {
    let members = [("outcome", outcome), ("paste_body", paste_body)];
    event_line_with(fields, "", &members)
}

/// Record the diagnostic refusal for an abandoned delivery: caller ledger
/// only (like the relay audit), the failed exit preserved, request state
/// untouched. The ONE writer both record paths share.
pub(crate) fn record_abandoned_delivery(
    dir: &Path,
    fields: &EventFields<'_>,
    held: crate::deliver::DeferHeld,
    err: &mut impl Write,
) -> io::Result<u8> {
    record_refusal(dir, fields, &held.describe(), (None, &[]), err)
}

/// The clause of a notice whose pointer was pasted but never proven on screen.
/// Nothing was submitted, and the pointer may still sit in the composer.
const NOTICE_UNPROVEN: &str =
    "notice not proven on screen, nothing submitted (pointer may remain staged in the pane)";

/// Record the diagnostic refusal for a notice that was not proven: the same
/// writer, the same action, so a read-back sees NOT delivered. `fields` names
/// the stored body, as the paste's receipt does.
pub(crate) fn record_unproven_notice(
    dir: &Path,
    fields: &EventFields<'_>,
    err: &mut impl Write,
) -> io::Result<u8> {
    record_refusal(dir, fields, NOTICE_UNPROVEN, (None, &[]), err)
}

/// The members a delivery's row carries beside [`EventFields`]: both launch
/// ids, and the extra members of an opening.
type DeliveryMembers<'a> = (Option<(&'a str, &'a str)>, &'a [(&'static str, &'a str)]);

/// Whether `event` is the delivery's own record of one unsubmitted paste of the
/// stored body `body_file` under `action`: that action's unconfirmed row, or,
/// where the paste was a `notice`, the refusal of a notice not proven on screen.
#[must_use]
pub(crate) fn records_paste(
    event: &crate::events::Event,
    body_file: &str,
    action: &str,
    notice: bool,
) -> bool {
    let summary = event.summary.as_deref();
    event.body_file.as_deref() == Some(body_file)
        && ((event.action == action
            && (summary_is_unconfirmed(summary) || crate::watchdog::pending_update(event)))
            || (notice
                && event.action == ABANDONED_ACTION
                && summary.is_some_and(|text| text.starts_with(&refusal_prefix(NOTICE_UNPROVEN)))))
}

/// The `action` row an unproven notice's record `row` becomes once its pointer
/// is submitted at `ts`: every member kept, the refusal taken off the summary,
/// `cross_session` added when asked. `None` where `row` is not that record.
#[must_use]
pub(crate) fn submitted_notice_line(
    row: &str,
    action: &str,
    ts: Timestamp,
    cross_session: bool,
) -> Option<String> {
    let Ok(Value::Obj(mut members)) = crate::json::parse(row) else {
        return None;
    };
    let text = |members: &[(String, Value)], key: &str| {
        members
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_str())
            .map(ToOwned::to_owned)
    };
    if text(&members, "action").as_deref() != Some(ABANDONED_ACTION) {
        return None;
    }
    let summary = text(&members, "summary")?
        .strip_prefix(&refusal_prefix(NOTICE_UNPROVEN))?
        .to_owned();
    for (key, value) in &mut members {
        match key.as_str() {
            "ts" => *value = Value::Str(ts.to_string()),
            "action" => *value = Value::str(action),
            "summary" => *value = Value::Str(summary.clone()),
            _ => {}
        }
    }
    members.retain(|(key, value)| key != "summary" || value.as_str() != Some(""));
    if cross_session && !members.iter().any(|(key, _)| key == "cross_session") {
        members.push(("cross_session".to_owned(), Value::Bool(true)));
    }
    let mut line = Value::Obj(members).render();
    line.push('\n');
    Some(line)
}

/// Match only the delivery clause. The sender's words after it can name
/// any refusal, including one for a different seat.
pub(crate) fn refused_for(row: &crate::events::Event, clause: &str) -> bool {
    row.action == ABANDONED_ACTION
        && row.actor != CONSOLE_SINK
        && row.unverifiable.is_none()
        && row
            .summary
            .as_deref()
            .is_some_and(|summary| summary.starts_with(&refusal_prefix(clause)))
}

/// What a refused delivery's row opens its summary with.
fn refusal_prefix(clause: &str) -> String {
    format!("refused: {clause}; ")
}

/// The one body of both refusals: `refused: <clause>; <summary>`, the summary
/// kept verbatim after the clause.
fn record_refusal(
    dir: &Path,
    fields: &EventFields<'_>,
    clause: &str,
    (launches, extra): DeliveryMembers<'_>,
    err: &mut impl Write,
) -> io::Result<u8> {
    let summary = format!("{}{}", refusal_prefix(clause), fields.summary);
    let line = render_event_line(
        &EventFields {
            action: ABANDONED_ACTION,
            summary: &summary,
            ..*fields
        },
        false,
        None,
        launches,
        extra,
    );
    if let Err(why) = store::open(dir).append_event(&line) {
        writeln!(
            err,
            "ae: {} to {} abandoned but its refusal event was not emitted: {why}",
            fields.action, fields.target,
        )?;
    }
    Ok(EXIT_FAILED)
}

/// A relay's carry keeps the failure group its delivery wrote, whole, and
/// nothing the carry writes after the delivery returns.
#[cfg(test)]
mod failed_carry {
    use std::io::{self, Write as _};

    use super::{Failed, FailedFault, Fault, ReasonClass, keep_failed};

    /// A failure whose fault is `pane-busy`.
    struct Busy;

    impl FailedFault for Busy {
        fn fault(&self) -> Fault {
            Fault::Class(ReasonClass::PaneBusy)
        }
    }

    #[test]
    fn a_queued_question_keeps_the_request_id_on_stdout_and_warns_on_stderr() {
        for action in ["ask", "review"] {
            let mut err = Vec::new();
            let code = super::record_told(
                None,
                (action, "request-id", "kid"),
                super::Receipt::Queued,
                Ok::<(), Busy>(()),
                |_, _| Ok(0),
                &mut err,
            );
            assert_eq!(code.ok(), Some(0));
            let words = String::from_utf8_lossy(&err);
            assert!(
                words.contains("queued") && words.contains("Do not send it again"),
                "{words}"
            );
        }
    }

    #[test]
    fn the_failure_group_is_kept_whole_and_a_later_diagnostic_is_not() {
        let mut err = Vec::new();
        let mut slot = None;
        let delivery = keep_failed(Some(&mut slot), &mut err, |err| {
            writeln!(err, "ae: send to w:boss ABANDONED — occupied.")?;
            writeln!(err, "ae: the recovery body is preserved at /m/b.")?;
            Ok::<_, io::Error>(Err::<(), _>(Busy))
        })
        .expect("the delivery ran");
        assert!(delivery.is_err());
        // What the carry writes once the delivery returned, such as a refusal
        // it could not record, reaches stderr and never the reason.
        writeln!(err, "ae: the refusal could not be recorded").expect("a later line");
        let said = "ae: send to w:boss ABANDONED — occupied.\n\
                    ae: the recovery body is preserved at /m/b.\n";
        assert_eq!(
            slot,
            Some(Failed {
                fault: Fault::Class(ReasonClass::PaneBusy),
                said: said.to_owned(),
                wait: None,
                refused: None,
            })
        );
        assert_eq!(
            String::from_utf8_lossy(&err),
            format!("{said}ae: the refusal could not be recorded\n")
        );
    }

    #[test]
    fn a_delivery_that_did_not_fail_leaves_no_failure() {
        let mut err = Vec::new();
        let mut slot = None;
        let delivery = keep_failed(Some(&mut slot), &mut err, |err| {
            writeln!(err, "ae: notice skipped")?;
            Ok::<_, io::Error>(Ok::<(), Busy>(()))
        })
        .expect("the delivery ran");
        assert!(delivery.is_ok());
        assert_eq!(slot, None);
        assert_eq!(String::from_utf8_lossy(&err), "ae: notice skipped\n");
    }

    /// A stderr that counts the flushes it is asked for.
    struct Counting(u32);

    impl io::Write for Counting {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn a_flush_of_the_tee_reaches_the_stderr_it_wraps() {
        let mut err = Counting(0);
        let mut slot = None;
        let delivery = keep_failed(Some(&mut slot), &mut err, |err| {
            err.flush()?;
            Ok::<_, io::Error>(Ok::<(), Busy>(()))
        })
        .expect("the delivery ran");
        assert!(delivery.is_ok());
        assert_eq!(err.0, 1, "the wrapped stderr was flushed once");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_terminated_listing_can_still_lack_a_pane_or_window() {
        let row = format!("$1|home|{UUID}|1|||@1|1|%1|main|lead||\n");
        let complete = format!("$1\n{row}");
        assert!(super::census(&complete, None).is_some());
        for torn in [
            complete.replace("@1|1", "@1|2"),
            complete.replace("|1|||", "|2|||"),
        ] {
            assert!(super::census(&torn, None).is_none());
        }
    }

    #[test]
    fn two_physical_sessions_cannot_own_one_uuid() {
        let listing = format!(
            "$1\n$2\n$1|home|{UUID}|1|||@1|1|%1|main|lead||\n\
                $2|keep|{UUID_B}|1|||@2|1|%2|main|lead||\n"
        );
        assert!(super::census(&listing, None).is_some());
        assert!(super::census(&listing.replace(UUID_B, UUID), None).is_none());
    }

    #[test]
    fn waitname_a_name_proves_its_server_only_without_tmux_tmpdir() {
        let moved = Some(std::ffi::OsStr::new("/t"));
        assert!(super::named_server_answers("/s/ae".as_ref(), "ae", None));
        assert!(!super::named_server_answers("/s/ae".as_ref(), "ae", moved));
        assert!(!super::named_server_answers("/s/ae".as_ref(), "x", None));
    }

    #[test]
    fn an_unmanaged_neighbor_matters_only_for_absence() {
        let listing = format!(
            "$1\n$2\n$1|home|{UUID}|1|||@1|1|%1|main|lead||\n\
                $2|shell||1|||@2|1|%2||||\n"
        );
        let rows = super::census(&listing, Some("home")).expect("the exact target");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pane, "%1");
        assert!(super::census(&listing, None).is_none());
    }

    #[test]
    fn a_held_seat_has_no_recovery_slot_even_with_its_witness() {
        let root = meta_dir("held-recovery", "");
        let dir = root.join("home");
        std::fs::create_dir(&dir).expect("session");
        let body = format!(
            "session=home\nsession_id={UUID}\ntmux_server_kind=socket\ntmux_server=/tmp/test\nschema=2\n\
                 seat.spawned.0=scout\nprofile.spawned.0=codex:gpt-5\nagent_bin.spawned.0=codex\n\
                 client.spawned.0=codex\ncompose_word.spawned.0=codex:gpt-5\nconfig_home.spawned.0=/account\n\
                 launch_id.spawned.0={UUID}\nharness_session.spawned.0={UUID_B}\ncapture_floor.spawned.0=100\n"
        );
        for (marker, want) in [
            ("", Some("spawned.0")),
            ("compose_held.spawned.0=1\n", None),
        ] {
            std::fs::write(dir.join("meta"), format!("{body}{marker}")).expect("record");
            let record = super::RecoveryRecord::read(&dir, "home").expect("intact roster");
            assert_eq!(record.slot("scout"), want);
        }
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn only_a_sibling_can_have_an_unmarked_shell() {
        let listing = "$1\n$1|keep|0199c0de-b702-4890-abcd-ef0123456789|1|||@1|1|%1||||\n";
        let rows = super::census(listing, None).expect("a complete session");
        let view = "$2|_aeview-1-1||1|$1|0199c0de-b702-4890-abcd-ef0123456789|@1|1|%1||||\n";
        let linked = format!("$2\n{listing}{view}");
        assert_eq!(super::census(&linked, None).map(|v| v.len()), Some(1));
        assert!(super::census(&format!("$2\n{view}"), None).is_none());
        assert!(rows[0].seatless("home"));
        assert!(!rows[0].seatless("keep"));
    }

    mod chatq1_spec;
    mod deliverfence_spec;

    mod steer {
        use super::super::{
            CONSOLE_SINK, SteerOrigin, SteerPhase, SteerState, SteerStates, WEB_ORIGIN,
            steer_states,
        };
        use crate::events::{Event, OriginMember};

        type Row = (Event, OriginMember);

        fn parsed(line: &str) -> Row {
            Event::parse_line_with_origin(line).expect("a well-formed row")
        }

        const ID: &str = "ae-20261215T090000Z-0badc0de";
        const A: &str = "0000000a";
        const B: &str = "0000000b";

        fn digest(fill: char) -> String {
            std::iter::repeat_n(fill, 64).collect()
        }

        fn row(action: &str, summary: &str, extra: &str) -> Row {
            let row = parsed(&format!(
                r#"{{"ts":"2026-12-15T09:00:00Z","actor":"{CONSOLE_SINK}","action":"{action}","ref":"{ID}","summary":"{summary}"{extra}}}"#
            ));
            assert_eq!(row.0.reference.as_deref(), Some(ID), "SETUP: the row's id");
            row
        }

        fn marker(attempt: &str, fill: char) -> Row {
            row(
                "steer-input",
                &format!("steer {attempt} {}", digest(fill)),
                "",
            )
        }

        fn withdrawn(attempt: &str) -> Row {
            row("steer-withdrawn", &format!("steer {attempt}"), "")
        }

        fn state(rows: &[Row]) -> SteerState {
            steer_states(rows, SteerOrigin::Console)
                .states
                .remove(ID)
                .unwrap_or_default()
        }

        /// What the carry writes is what the reducer reads: a console marker
        /// and its withdrawal by attempt, and a web marker only in the web's
        /// read.
        #[test]
        fn the_written_steer_rows_fold_back_by_origin_and_attempt() {
            use super::super::{STEER_INPUT_ACTION, STEER_WITHDRAWN_ACTION, steer_line};
            let summary = format!("steer {A} {}", digest('a'));
            let written = |action, summary: &str, web| {
                parsed(steer_line(action, ID, summary, "/b/body", web).trim_end())
            };
            let console = written(STEER_INPUT_ACTION, &summary, false);
            assert_eq!(console.1, OriginMember::Absent);
            assert_eq!(console.0.body_file.as_deref(), Some("/b/body"));
            assert_eq!(
                state(std::slice::from_ref(&console)).phase,
                SteerPhase::Live(A.into())
            );
            let back = written(STEER_WITHDRAWN_ACTION, &format!("steer {A}"), false);
            assert_eq!(state(&[console, back]).phase, SteerPhase::Withdrawn);
            let web = written(STEER_INPUT_ACTION, &summary, true);
            assert_eq!(web.1, OriginMember::Web);
            assert_eq!(state(std::slice::from_ref(&web)).phase, SteerPhase::None);
            let read = steer_states(&[web], SteerOrigin::Web).states.remove(ID);
            assert_eq!(
                read.map(|state| state.phase),
                Some(SteerPhase::Live(A.into()))
            );
        }

        #[test]
        fn a_marker_holds_its_record_until_its_own_withdrawal() {
            let live = state(&[marker(A, 'a')]);
            assert_eq!(live.phase, SteerPhase::Live(A.to_owned()));
            assert!(live.pauses());
            assert!(live.holds(&digest('a')));
            assert!(!live.holds(&digest('c')), "an unrelated record is offered");
            let freed = state(&[marker(A, 'a'), withdrawn(A)]);
            assert_eq!(freed.phase, SteerPhase::Withdrawn);
            assert!(!freed.pauses() && !freed.holds(&digest('a')));
            let other = state(&[marker(A, 'a'), withdrawn(B)]);
            assert_eq!(
                other.phase,
                SteerPhase::Live(A.to_owned()),
                "another attempt"
            );
            let again = state(&[marker(A, 'a'), withdrawn(A), marker(B, 'b')]);
            assert_eq!(again.phase, SteerPhase::Live(B.to_owned()));
            assert!(again.holds(&digest('b')) && !again.holds(&digest('a')));
            assert_eq!(
                steer_states(&[], SteerOrigin::Console),
                SteerStates::default()
            );
        }

        #[test]
        fn a_second_attempt_over_a_live_sent_or_closed_one_is_held_for_good() {
            let ask = row("ask", "the ask", "");
            let closed = row("steer-closed", "", "");
            for (label, before) in [
                ("live", vec![marker(A, 'a')]),
                ("sent", vec![marker(A, 'a'), ask]),
                ("closed", vec![marker(A, 'a'), closed.clone()]),
            ] {
                let mut rows = before;
                rows.extend([marker(B, 'b'), withdrawn(B), withdrawn(A)]);
                let held = state(&rows);
                assert_eq!(held.phase, SteerPhase::Conflict, "{label}");
                assert!(held.pauses(), "{label}");
                assert!(
                    held.holds(&digest('a')) && held.holds(&digest('b')),
                    "{label}"
                );
                assert!(!held.holds(&digest('c')), "{label}");
            }
            let closed_conflict = state(&[marker(A, 'a'), marker(B, 'b'), closed]);
            assert_eq!(closed_conflict.phase, SteerPhase::Closed);
            assert!(!closed_conflict.pauses());
            assert!(closed_conflict.holds(&digest('a')) && closed_conflict.holds(&digest('b')));
            for summary in [
                "steer 0000000A ".to_owned() + &digest('a'),
                format!("steer {A} {}", digest('g')),
                format!("steer {A}"),
                format!("steer {A} {} more", digest('a')),
                String::new(),
            ] {
                let damaged = state(&[row("steer-input", &summary, "")]);
                assert_eq!(damaged.phase, SteerPhase::Conflict, "{summary:?}");
                assert!(damaged.any && damaged.holds(&digest('c')), "{summary:?}");
            }
        }

        #[test]
        fn only_a_verified_opening_after_a_live_marker_reads_sent() {
            let sent = state(&[marker(A, 'a'), row("ask", "the ask", "")]);
            assert_eq!(sent.phase, SteerPhase::Sent);
            assert!(!sent.pauses() && sent.holds(&digest('a')));
            let doubted = state(&[
                marker(A, 'a'),
                row("ask", "the ask", r#","unverifiable":"""#),
            ]);
            assert_eq!(doubted.phase, SteerPhase::Live(A.to_owned()));
            let freed = state(&[marker(A, 'a'), withdrawn(A), row("ask", "the ask", "")]);
            assert_eq!(
                freed.phase,
                SteerPhase::Withdrawn,
                "the ordinary read-back decides"
            );
            assert!(
                steer_states(&[row("ask", "the ask", "")], SteerOrigin::Console)
                    .states
                    .is_empty(),
                "an opening with no marker is no steer"
            );
            let closed = state(&[marker(A, 'a'), row("steer-closed", "", "")]);
            assert_eq!(closed.phase, SteerPhase::Closed);
            assert!(!closed.pauses() && closed.holds(&digest('a')));
        }

        #[test]
        fn the_web_and_the_console_read_only_their_own_markers() {
            let web = row(
                "steer-input",
                &format!("steer {A} {}", digest('a')),
                &format!(r#","origin":"{WEB_ORIGIN}""#),
            );
            assert_eq!(
                (web.0.origin.as_deref(), web.1),
                (Some(WEB_ORIGIN), OriginMember::Web),
                "SETUP: the web origin"
            );
            assert!(
                steer_states(std::slice::from_ref(&web), SteerOrigin::Console)
                    .states
                    .is_empty()
            );
            let read = steer_states(std::slice::from_ref(&web), SteerOrigin::Web);
            assert_eq!(
                read.states.get(ID).map(|state| &state.phase),
                Some(&SteerPhase::Live(A.to_owned()))
            );
            let web_ask = row("ask", "the ask", &format!(r#","origin":"{WEB_ORIGIN}""#));
            let console = state(&[marker(A, 'a'), web_ask]);
            assert_eq!(
                console.phase,
                SteerPhase::Live(A.to_owned()),
                "a web opening settles no console steer"
            );
            let web_read = steer_states(&[web, row("ask", "the ask", "")], SteerOrigin::Web);
            assert_eq!(
                web_read.states.get(ID).map(|state| &state.phase),
                Some(&SteerPhase::Live(A.to_owned())),
                "a console opening settles no web steer"
            );
            let agent = parsed(&format!(
                r#"{{"ts":"2026-12-15T09:00:00Z","actor":"codex:lead","action":"steer-input","ref":"{ID}","summary":"steer {A} {}"}}"#,
                digest('a')
            ));
            assert_eq!(
                agent.0.reference.as_deref(),
                Some(ID),
                "SETUP: the row's id"
            );
            assert_eq!(
                steer_states(&[agent], SteerOrigin::Console),
                SteerStates::default(),
                "only the console's rows"
            );
        }

        #[test]
        fn a_marker_that_names_no_id_holds_every_record() {
            for unnamed in [r#""ref":"","#, ""] {
                let event = parsed(&format!(
                    r#"{{"ts":"2026-12-15T09:00:00Z","actor":"{CONSOLE_SINK}","action":"steer-input",{unnamed}"summary":"steer {A} {}"}}"#,
                    digest('a')
                ));
                assert!(
                    event.0.reference.as_deref().is_none_or(str::is_empty),
                    "SETUP: no id"
                );
                let read = steer_states(std::slice::from_ref(&event), SteerOrigin::Console);
                assert!(read.damaged && read.holds(&digest('c')), "{unnamed:?}");
                assert!(
                    !steer_states(&[event], SteerOrigin::Web).damaged,
                    "another origin's read is not damaged"
                );
            }
            let withdrawal = parsed(&format!(
                r#"{{"ts":"2026-12-15T09:00:00Z","actor":"{CONSOLE_SINK}","action":"steer-withdrawn","summary":"steer {A}"}}"#
            ));
            assert!(
                !steer_states(&[withdrawal], SteerOrigin::Console).damaged,
                "an unnamed withdrawal frees nothing and damages nothing"
            );
            let held = steer_states(&[marker(A, 'a')], SteerOrigin::Console);
            assert!(held.holds(&digest('a')) && !held.holds(&digest('c')));
        }

        /// A damaged `origin` member reads as no label to every display reader;
        /// here it proves no ownership: its marker holds every record in both
        /// reads, and its opening, withdrawal or close settles and frees nothing.
        #[test]
        fn a_malformed_origin_holds_every_record_and_settles_nothing() {
            for (label, member) in [
                (
                    "duplicate",
                    format!(r#","origin":"{WEB_ORIGIN}","origin":"{WEB_ORIGIN}""#),
                ),
                ("wrong type", r#","origin":7"#.to_owned()),
                ("unknown", r#","origin":"elsewhere""#.to_owned()),
            ] {
                let input = row(
                    "steer-input",
                    &format!("steer {A} {}", digest('a')),
                    &member,
                );
                assert_eq!(
                    (input.0.origin.as_deref(), input.1),
                    (None, OriginMember::Malformed),
                    "SETUP: {label} reads as no label and as malformed"
                );
                for read in [SteerOrigin::Console, SteerOrigin::Web] {
                    let folded = steer_states(std::slice::from_ref(&input), read);
                    assert!(
                        folded.damaged && folded.holds(&digest('c')),
                        "{label} {read:?}"
                    );
                    assert!(folded.states.is_empty(), "{label} {read:?}");
                }
                for (other, extra) in [
                    (row("ask", "the ask", &member), "an opening"),
                    (withdrawn_with(A, &member), "a withdrawal"),
                    (row("steer-closed", "", &member), "a close"),
                ] {
                    let console = state(&[marker(A, 'a'), other.clone()]);
                    assert_eq!(
                        console.phase,
                        SteerPhase::Live(A.to_owned()),
                        "{label} {extra} on the console"
                    );
                    let web_marker = row(
                        "steer-input",
                        &format!("steer {A} {}", digest('a')),
                        &format!(r#","origin":"{WEB_ORIGIN}""#),
                    );
                    let web = steer_states(&[web_marker, other], SteerOrigin::Web);
                    assert_eq!(
                        web.states.get(ID).map(|state| &state.phase),
                        Some(&SteerPhase::Live(A.to_owned())),
                        "{label} {extra} on the web"
                    );
                }
            }
        }

        fn withdrawn_with(attempt: &str, extra: &str) -> Row {
            row("steer-withdrawn", &format!("steer {attempt}"), extra)
        }
    }

    use super::{
        CorrelationGap, CorrelationOutcome, CrossSession, EventFields, IdentityTriple, Kind,
        Lookup, Parsed, ResolveError, Resolved, Sender, Usage, across_cut_with,
        caller_matches_live, caller_matches_recorded_target, compose, correlate_uuid, event_line,
        is_blank, is_external, is_request_id, lookup, named_server, pane_server, parse, pick,
        record_tracked_delivery, refusal, reply_command, request_id, retain_correlation, run,
        triple_from_viewer,
    };
    use crate::deliver::DeferHeld;
    use crate::inventory::ServerId;
    use crate::meta::Selector;
    use crate::time::Timestamp;
    use crate::tmux::ObservedAgent;

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    /// A sessions root under the temp dir with one session subdir per `(name,
    /// meta)`, each carrying the given meta text.
    fn sessions_root(tag: &str, sessions: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir()
            .join(format!("aetrsrv.{}.{tag}", std::process::id()))
            .join("sessions");
        let _ = std::fs::remove_dir_all(&root);
        for (name, meta) in sessions {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).expect("a session dir");
            std::fs::write(dir.join("meta"), meta).expect("a meta file");
        }
        std::fs::create_dir_all(&root).expect("a sessions root");
        root
    }

    const SOCK_A: &str = "session=a\ntmux_server_kind=socket\ntmux_server=/srv/a.sock\n";
    const SOCK_B: &str = "session=b\ntmux_server_kind=socket\ntmux_server=/srv/b.sock\n";

    #[test]
    fn web_origin_extra_keeps_the_console_actor_on_the_opening() {
        let fields = EventFields::new(
            Timestamp::from_epoch(1_779_175_785),
            "console:local",
            "ask",
            "lead",
            "ae-20260519T072945Z-00000001",
            "",
            "",
            "main",
            "session",
            "question",
            "",
        );
        for (extra, expected) in [
            (&[][..], None),
            (&[("origin", "web:local")][..], Some("web:local")),
        ] {
            let line = super::render_event_line(&fields, false, None, None, extra);
            let row = crate::json::parse(&line).expect("the journal row is JSON");
            assert_eq!(row.get_str("actor"), Some("console:local"));
            assert_eq!(row.get_str("action"), Some("ask"));
            assert_eq!(row.get_str("origin"), expected);
        }
    }

    #[test]
    fn a_redirect_receipt_keeps_any_input_that_may_have_reached_the_pane() {
        use super::Receipt;
        use crate::deliver::{Failure, Request, Shape, Stage};

        let server = ServerId::Ambient;
        let root = std::path::Path::new("/chattarget-fixture");
        let pin = super::RolePin {
            name: "role",
            root,
            server: &server,
            uuid: UUID,
        };
        let request = Request {
            dir: root,
            server: &server,
            pane: "%1",
            logged_target: "lead",
            target_session: "role",
            pane_slot: "main",
            own_session: "role",
            action: "ask",
            reference: "ae-20260930T060500Z-000000ff",
            actor: super::CONSOLE_SINK,
            body: "choose D44",
            shape: Shape::Send,
            defer: std::time::Duration::ZERO,
            composed: crate::tool::Composed::NONE,
        };
        let refusal = |stage| Failure::Refused {
            body_file: "saved".into(),
            stage,
        };
        let notice = Failure::Unconfirmed {
            body_file: "saved".into(),
            framed: "choose D44".into(),
            notice: true,
        };
        for (failure, expected) in [
            (refusal(Stage::BeforeInput), Receipt::NotDelivered),
            (refusal(Stage::Pasted), Receipt::Uncertain),
            (refusal(Stage::Entered), Receipt::Uncertain),
            (notice, Receipt::Uncertain),
        ] {
            super::set_test_delivery(Err(failure.clone()));
            let mut actual = None;
            let result = super::deliver_receipted(
                &request,
                Some(&mut actual),
                None,
                None,
                Some(pin),
                Ok(None),
                &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(result, Err(failure));
            assert_eq!(actual, Some(expected));
        }
    }

    #[test]
    fn spawnwin_late_death_receipts_keep_the_delivery_stage() {
        use super::Receipt;
        use crate::deliver::{Failure, PaneLiveness, Stage};

        let gone = |stage| Failure::Gone {
            body_file: "saved".into(),
            stage,
            liveness: PaneLiveness::Dead,
        };
        let receipt_words = |failure| {
            let delivery = Err(failure);
            (
                Receipt::of(&delivery, false).word(),
                Receipt::of(&delivery, true).word(),
            )
        };

        // Rows are before paste, after paste, and after Enter.
        // Columns are ordinary (including relay) and redirected delivery.
        assert_eq!(
            [
                receipt_words(Failure::DeadPane),
                receipt_words(gone(Stage::Pasted)),
                receipt_words(gone(Stage::Entered)),
            ],
            [
                ("not-delivered", "not-delivered"),
                ("not-delivered", "uncertain"),
                ("uncertain", "uncertain"),
            ]
        );
        assert_eq!(
            receipt_words(Failure::Unproven {
                body_file: "saved".into(),
            }),
            ("not-delivered", "not-delivered")
        );
    }

    #[test]
    fn a_non_redirect_receipt_keeps_the_definitive_refusals() {
        use super::Receipt;
        use crate::deliver::{Failure, Stage};

        let refusal = |stage| Failure::Refused {
            body_file: "saved".into(),
            stage,
        };
        let notice = Failure::Unconfirmed {
            body_file: "saved".into(),
            framed: "choose D44".into(),
            notice: true,
        };
        for failure in [refusal(Stage::Pasted), refusal(Stage::Entered), notice] {
            let delivery = Err(failure);
            assert_eq!(
                Receipt::of(&delivery, false),
                Receipt::NotDelivered,
                "ordinary delivery {delivery:?}"
            );
        }
    }

    #[test]
    fn the_tracked_address_guard_refuses_a_correlated_but_replaced_redirect_role() {
        let name = "chattarget-role-pin";
        let sessions = sessions_root("redirect-role-pin", &[(name, "")]);
        let root = sessions.parent().unwrap();
        let dir = sessions.join(name);
        let overlay = root.join("orchestrator.config");
        std::fs::write(
            dir.join("meta"),
            format!("session={name}\nsession_id={UUID}\nmeta_agent=true\nlocal_config={}\nseat.main=lead\n", overlay.display()),
        ).unwrap();
        let server = ServerId::Ambient;
        let target = Resolved {
            pane: "%7".into(),
            agent: "lead".into(),
            slot: "main".into(),
            session: name.into(),
        };
        super::set_test_address_observation(
            crate::tmux::ObservedViewer {
                session: Some(name.into()),
                session_uuid: crate::tmux::OptionReading::Set(UUID.into()),
                slot: Some("main".into()),
                agent: Some("lead".into()),
                ..crate::tmux::ObservedViewer::default()
            },
            crate::tmux::SessionIdentity {
                id: "$0".into(),
                created: "1".into(),
            },
        );
        let pin = super::RolePin {
            name,
            root,
            server: &server,
            uuid: UUID_B,
        };
        let result = super::admit(
            &dir,
            &server,
            &target,
            super::AddressMode::Owner,
            None,
            (None, Some(pin)),
        );
        super::clear_test_hooks();
        assert!(matches!(
            result,
            Err(super::Refusal::Role(why)) if why == "confirmed orchestrator target changed before delivery"
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_guard_binds_only_to_the_uuid_its_snapshot_correlates() {
        let name = "bound-to";
        let sessions = sessions_root("bound-to", &[(name, "")]);
        let root = sessions.parent().unwrap();
        let dir = sessions.join(name);
        std::fs::write(
            dir.join("meta"),
            format!("session={name}\nsession_id={UUID}\nseat.main=lead\n"),
        )
        .unwrap();
        let server = ServerId::Ambient;
        let target = Resolved {
            pane: "%7".into(),
            agent: "lead".into(),
            slot: "main".into(),
            session: name.into(),
        };
        let admitted = || {
            super::set_test_address_observation(
                crate::tmux::ObservedViewer {
                    session: Some(name.into()),
                    session_uuid: crate::tmux::OptionReading::Set(UUID.into()),
                    slot: Some("main".into()),
                    agent: Some("lead".into()),
                    ..crate::tmux::ObservedViewer::default()
                },
                crate::tmux::SessionIdentity {
                    id: "$0".into(),
                    created: "1".into(),
                },
            );
            let guard = super::admit(
                &dir,
                &server,
                &target,
                super::AddressMode::Initiate,
                None,
                (None, None),
            );
            super::clear_test_hooks();
            guard.unwrap()
        };
        assert!(admitted().bound_to(UUID), "the correlated uuid binds");
        assert!(
            admitted().bound_to(&UUID.to_ascii_uppercase()),
            "compared in canonical form"
        );
        assert!(!admitted().bound_to(UUID_B), "another uuid does not bind");
        assert!(
            !admitted().bound_to("not-a-uuid"),
            "a non-uuid binds nothing"
        );
        assert!(!admitted().bound_to(""), "an empty uuid binds nothing");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn named_server_reads_the_target_sessions_own_recorded_server_not_the_callers() {
        let root = sessions_root("named-ok", &[("a", SOCK_A), ("b", SOCK_B)]);
        let a = root.join("a");
        // An unqualified target enumerates on the CALLER's own recorded server.
        assert_eq!(
            named_server(&a, "a", "a"),
            Ok(ServerId::Selected(Selector::Socket("/srv/a.sock".into()))),
        );
        // A cross-session target enumerates on the TARGET's server, read from
        // the TARGET's own meta — the whole point of correction 1.
        assert_eq!(
            named_server(&a, "b", "a"),
            Ok(ServerId::Selected(Selector::Socket("/srv/b.sock".into()))),
        );
    }

    #[test]
    fn named_server_fails_closed_two_ways() {
        let root = sessions_root("named-bad", &[("a", SOCK_A), ("blank", "session=blank\n")]);
        let a = root.join("a");
        // A recorded selector that is Missing (no usable pointer) REFUSES rather
        // than falling back to the ambient server — the mis-route correction 2
        // closes.
        assert_eq!(
            named_server(&a, "blank", "a"),
            Err(ResolveError::UnresolvableServer {
                session: "blank".to_owned(),
            }),
        );
        // A session with no meta at all cannot be located — SessionNotFound, not
        // an ambient guess.
        assert_eq!(
            named_server(&a, "ghost", "a"),
            Err(ResolveError::SessionNotFound("ghost".to_owned())),
        );
    }

    #[test]
    fn pane_server_uses_the_recorded_server_when_usable_and_ambient_otherwise() {
        let root = sessions_root("pane", &[("a", SOCK_A), ("blank", "session=blank\n")]);
        // A raw pane is unambiguous, so a usable recorded server only reads its
        // stamps…
        assert_eq!(
            pane_server(&root.join("a")),
            ServerId::Selected(Selector::Socket("/srv/a.sock".into())),
        );
        // …and an unusable or absent one degrades to ambient rather than
        // refusing (no roster is enumerated, so no name can be mis-routed).
        assert_eq!(pane_server(&root.join("blank")), ServerId::Ambient);
        assert_eq!(pane_server(&root.join("absent")), ServerId::Ambient);
    }

    fn roster(rows: &[(&str, &str)]) -> Vec<ObservedAgent> {
        rows.iter()
            .map(|(pane, agent)| ObservedAgent {
                pane: (*pane).to_owned(),
                agent: (*agent).to_owned(),
            })
            .collect()
    }

    #[test]
    fn argv_reads_as_the_helper_reads_it() {
        assert_eq!(
            parse(&words(&["cl:w", "two", "words"])),
            Ok(Parsed {
                cross_session: false,
                target: "cl:w".to_owned(),
                body: "two words".to_owned()
            })
        );
        assert_eq!(parse(&words(&["cl:w"])), Err(Usage));
        assert_eq!(parse(&[]), Err(Usage));
        assert_eq!(
            parse(&words(&["--cross-session", "@other:cl:w", "question"])),
            Ok(Parsed {
                cross_session: true,
                target: "@other:cl:w".to_owned(),
                body: "question".to_owned(),
            })
        );
        assert_eq!(parse(&words(&["--cross-session", "cl:w"])), Err(Usage));
        assert!(is_blank(" \t\n\u{b}\u{c}\r"));
        assert!(is_blank(""));
        assert!(!is_blank(" x "));
        assert!(refusal("ask").starts_with("ae: ask REFUSED — the message body is empty"));
        assert!(
            is_external("telegram:123") && is_external("ae:compact:u") && !is_external("ae:other")
        );
    }

    #[test]
    fn is_external_is_exactly_the_three_permanent_ae_namespaces() {
        for accepted in [
            "ae:compact:0199c0de",
            "ae:reboot:0199c0de",
            "ae:seats:0199c0de",
        ] {
            assert!(is_external(accepted), "{accepted}");
        }
        for refused in [
            "ae:",
            "ae:compact",
            "ae:seats",
            "ae:seatsx:",
            "ae:reboots:",
            "ae:other:x",
        ] {
            assert!(!is_external(refused), "{refused}");
        }
    }

    #[test]
    fn the_console_sink_is_external_by_exact_spelling_only() {
        assert!(is_external(super::CONSOLE_SINK));
        for refused in [
            "console:",
            "console:x",
            "console:localx",
            "console:local:",
            "Console:local",
            "console:orchestrator",
        ] {
            assert!(!is_external(refused), "{refused}");
        }
    }

    #[test]
    fn only_the_exact_sink_reads_as_the_human_and_everyone_else_passes_through() {
        use super::{CONSOLE_DISPLAY, display_sender};
        assert_eq!(display_sender(super::CONSOLE_SINK), CONSOLE_DISPLAY);
        for passthrough in [
            "console:",
            "console:x",
            "console:localx",
            "console:local:",
            "Console:local",
            "lead",
            "cl:lead",
            "telegram:123",
        ] {
            assert_eq!(display_sender(passthrough), passthrough, "{passthrough}");
        }
    }

    #[test]
    fn a_non_chat_asker_footer_is_the_one_reply_line_without_the_style_line() {
        let text = super::compose(
            super::Kind::Ask,
            "ae-1",
            "cl:lead",
            "why?",
            "/s/reply --as \"cl:w\" \"ae-1\" \"<your reply>\"",
        );
        assert_eq!(
            text,
            "REQUEST ae-1 from cl:lead: why?\n\nReply only with: /s/reply --as \"cl:w\" \"ae-1\" \"<your reply>\""
        );
    }

    #[test]
    fn a_chat_asker_footer_carries_the_one_reply_style_line() {
        use super::{CHAT_REPLY_STYLE, CONSOLE_DISPLAY};
        assert!(
            CHAT_REPLY_STYLE.is_ascii() && !CHAT_REPLY_STYLE.contains('\n'),
            "one plain-ASCII line: {CHAT_REPLY_STYLE:?}"
        );
        let text = super::compose(super::Kind::Ask, "ae-1", CONSOLE_DISPLAY, "why?", "cmd");
        assert!(
            text.ends_with(&format!("\n\nReply only with: cmd\n{CHAT_REPLY_STYLE}")),
            "{text}"
        );
    }

    /// Wrong implementations caught, one per fact: a style that never says the
    /// answer must stand alone (a phone shows text only), one that lets a file
    /// carry the answer, one that omits the path rule (absolute, no spaces,
    /// because ae never links a path with a space), one that puts the path first.
    #[test]
    fn the_reply_style_tells_the_answer_to_stand_alone_and_a_report_file_to_follow_it() {
        let style = super::CHAT_REPLY_STYLE;
        for fact in [
            "must stand alone, as a phone shows text only.",
            "a substantial report in ONE local self-contained file;",
            "add its absolute path, no spaces, after the answer.",
        ] {
            assert!(style.contains(fact), "{fact:?} missing: {style:?}");
        }
        assert!(
            !style.contains('"') && !style.contains('\''),
            "no quote a shell could read: {style:?}"
        );
    }

    /// A stored ask keeps the style line it was framed with: one framed with
    /// the older line reads back as the current one does, never as a refusal.
    /// The older line is frozen here, independent of the constant.
    #[test]
    fn a_stored_ask_framed_with_the_earlier_style_line_still_reads_back() {
        const EARLIER: &str = "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more.";
        let id = "ae-20260930T060000Z-0000abcd";
        let sender = super::CONSOLE_DISPLAY;
        let current = compose(Kind::Ask, id, sender, "why?", "/x/reply \"<your reply>\"");
        let earlier = current.replace(super::CHAT_REPLY_STYLE, EARLIER);
        assert!(earlier.ends_with(EARLIER), "{earlier}");
        let accepted = super::ACCEPTED_CHAT_REPLY_STYLES;
        assert_eq!(
            accepted[0],
            super::CHAT_REPLY_STYLE,
            "the current line first"
        );
        assert!(accepted.contains(&EARLIER), "the older line stays accepted");
        let frame =
            |text: &str| crate::provenance::first_line(&crate::provenance::peer(sender), text);
        assert_eq!(super::uncompose_ask(&frame(&earlier), id), Some("why?"));
        assert_eq!(super::uncompose_ask(&frame(&current), id), Some("why?"));
        let altered = earlier.replace("15 lines", "16 lines");
        assert_eq!(super::uncompose_ask(&frame(&altered), id), None);
    }

    #[test]
    fn webmd_reply_style_keeps_both_released_footer_envelopes_readable() {
        const OLD: [&str; 2] = [
            "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more. The reply must stand alone, as a phone shows text only. Put a substantial report in ONE local self-contained file; add its absolute path, no spaces, after the answer.",
            "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more.",
        ];
        let id = "ae-20261128T201500Z-0000abcd";
        let sender = super::CONSOLE_DISPLAY;
        let command = "/x/reply \"<your reply>\"";
        let current = super::compose(Kind::Ask, id, sender, "question", command);
        let prefix = current
            .strip_suffix(super::CHAT_REPLY_STYLE)
            .unwrap_or_else(|| panic!("chat ask missing its reply footer: {current}"));
        let peer = crate::provenance::peer(sender);
        for line in [super::CHAT_REPLY_STYLE, OLD[0], OLD[1]] {
            let frame = crate::provenance::first_line(&peer, &format!("{prefix}{line}"));
            assert_eq!(super::uncompose_ask(&frame, id), Some("question"), "{line}");
        }
        let guidance = super::CHAT_REPLY_STYLE.to_ascii_lowercase();
        assert!(
            guidance.contains("markdown")
                && guidance.contains("bold")
                && guidance.contains("italic"),
            "the footer does not offer basic Markdown: {guidance}"
        );
        assert!(
            !guidance.contains("no tables, headings or bold"),
            "the old prohibition survived: {guidance}"
        );
    }

    #[test]
    fn the_id_has_the_frozen_shape_and_the_message_the_frozen_bytes() {
        let now = Timestamp::parse("2026-08-27T07:11:12Z").unwrap();
        let id = request_id("review", now, u64::MAX);
        assert_eq!(id, "review-20260827T071112Z-ffffffff");
        assert_eq!(id.split('-').count(), 3, "parsed on dashes");
        let cmd = reply_command(
            std::path::Path::new("/h/.ae/sessions/s"),
            "cl:w",
            &id,
            Kind::Review.reply_label(),
        );
        assert_eq!(
            cmd,
            "/h/.ae/sessions/s/reply --as \"cl:w\" \"review-20260827T071112Z-ffffffff\" \"<your review>\""
        );
        let text = compose(Kind::Review, &id, "cl:lead", "look at x", &cmd);
        assert_eq!(
            text,
            format!(
                "REVIEW REQUEST {id} from cl:lead: look at x\n\n{}\n\nReply only with: {cmd}",
                super::REVIEW_INSTRUCTIONS
            )
        );
    }

    #[test]
    fn the_reply_spelling_chooser_uses_the_short_form_only_for_installed_canonical_sessions() {
        let cases = [
            (
                "/h/.ae/sessions/s",
                "s",
                true,
                "ae @s reply --as \"cl:w\" \"ae-1\" \"<your reply>\"",
            ),
            (
                "/h/.ae/sessions/s",
                "s",
                false,
                "/h/.ae/sessions/s/reply --as \"cl:w\" \"ae-1\" \"<your reply>\"",
            ),
            (
                "/h/.ae/sessions/old.name",
                "old.name",
                true,
                "/h/.ae/sessions/old.name/reply --as \"cl:w\" \"ae-1\" \"<your reply>\"",
            ),
        ];
        for (dir, session, installed, command) in cases {
            let footer = compose(
                Kind::Ask,
                "ae-1",
                "cl:lead",
                "question",
                &super::reply_command_for(
                    std::path::Path::new(dir),
                    session,
                    "cl:w",
                    "ae-1",
                    Kind::Ask.reply_label(),
                    installed,
                ),
            );
            assert!(
                footer.ends_with(&format!("\n\nReply only with: {command}")),
                "{footer}"
            );
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_unconfirmed_request_event_remains_replyable() {
        let dir =
            std::env::temp_dir().join(format!("ae-tracked-unconfirmed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let body_file = dir.join("messages/ae-20260827T071112Z-00000001.ask.body.txt");
        let id = "ae-20260827T071112Z-00000001";
        let fields = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "ask",
            target: "worker",
            reference: id,
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "the question",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_tracked_delivery(
            &dir,
            &fields,
            Err(crate::deliver::Failure::Unconfirmed {
                body_file: body_file.display().to_string(),
                framed: "framed".to_owned(),
                notice: false,
            }),
            None,
            &mut err,
        )
        .expect("the pending request event is recorded");
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8(err).expect("the pending notice is utf-8"),
            "ae: ask ae-20260827T071112Z-00000001 recorded as pending; look at the pane first; re-send only if the text is not there.\n"
        );

        let event = std::fs::read_to_string(dir.join("events.jsonl")).expect("the event ledger");
        assert!(event.contains("\"summary\":\"[unconfirmed] the question\""));
        assert!(event.contains(&format!("\"body_file\":\"{}\"", body_file.display())));
        let found = crate::reply::find(&dir, id).expect("reply resolves an unconfirmed request id");
        assert_eq!(found.id, id.as_bytes());
        assert_eq!(found.status, crate::requests::Status::Pending);
        assert_eq!(found.summary, b"[unconfirmed] the question");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test forces a target-ledger write failure in isolated state"
    )]
    fn a_failed_target_mirror_is_loud_and_keeps_the_caller_event() {
        let root = std::env::temp_dir().join(format!(
            "ae-tracked-cross-audit-failure-{}",
            std::process::id()
        ));
        let caller = root.join("caller");
        let target = root.join("target");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&caller).expect("caller session directory");
        std::fs::create_dir_all(target.join("events.jsonl"))
            .expect("a directory blocks the target event file");
        let fields = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "ask",
            target: "@target:worker",
            reference: "ae-1",
            actor_slot: "main",
            actor_session: "caller",
            target_slot: "worker.0",
            target_session: "target",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "question",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_tracked_delivery(
            &caller,
            &fields,
            Ok(crate::deliver::Delivered {
                body_file: "/messages/ae-1.ask.body.txt".to_owned(),
                framed: "framed".to_owned(),
                verification: crate::deliver::DeliveryVerification::Verified,
            }),
            Some(CrossSession {
                caller: "caller",
                target: "target",
            }),
            &mut err,
        )
        .expect("the diagnostic is writable");
        assert_eq!(code, crate::state::EXIT_FAILED);
        let caller_event =
            std::fs::read_to_string(caller.join("events.jsonl")).expect("the caller audit remains");
        assert!(caller_event.contains("\"cross_session\":true"));
        let diagnostic = String::from_utf8(err).expect("the diagnostic is utf-8");
        assert_eq!(diagnostic.lines().count(), 1, "{diagnostic}");
        assert!(
            diagnostic.starts_with(
                "ae: ask ae-1 was delivered to @target:worker but its event was not emitted:"
            ),
            "{diagnostic}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The words of the asking side alone: a reply has no answer to match.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test blocks its isolated event ledger"
    )]
    fn askfirst_a_question_without_a_row_arrived_and_is_not_asked_again() {
        let dir = std::env::temp_dir().join(format!("ae-tracked-no-row-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("events.jsonl")).expect("a directory blocks the ledger");
        for (action, asks) in [("ask", true), ("review", true), ("reply", false)] {
            let fields = EventFields::new(
                Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
                "lead",
                action,
                "worker",
                "ae-1",
                "main",
                "s",
                "worker.0",
                "s",
                "text",
                "",
            );
            let delivered = Ok(crate::deliver::Delivered {
                body_file: String::new(),
                framed: "framed".to_owned(),
                verification: crate::deliver::DeliveryVerification::Verified,
            });
            let mut err = Vec::new();
            let code = record_tracked_delivery(&dir, &fields, delivered, None, &mut err)
                .expect("the diagnostic is writable");
            assert_eq!(code, crate::state::EXIT_FAILED, "{action}");
            let said = String::from_utf8(err).expect("the diagnostic is utf-8");
            assert_eq!(said.lines().count(), 1, "{said}");
            assert!(
                said.starts_with(&format!(
                    "ae: {action} ae-1 was delivered to worker but its event was not emitted: "
                )),
                "{said}"
            );
            let words = said.to_lowercase();
            let unmatched = [
                "no answer can be matched",
                "cannot be matched",
                "cannot match",
            ]
            .iter()
            .any(|gap| words.contains(gap));
            assert_eq!(unmatched, asks, "no answer fits it: {said}");
            let warned = ["not ask", "not repeat", "not send it again"]
                .iter()
                .any(|advice| words.contains(advice));
            assert_eq!(warned, asks, "one question is enough: {said}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn a_notice_unconfirmed_delivery_is_journaled_as_not_delivered_and_opens_no_request() {
        let dir = std::env::temp_dir().join(format!(
            "ae-tracked-notice-unconfirmed-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let fields = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "ask",
            target: "worker",
            reference: "ae-20260827T071112Z-00000002",
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "the question",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_tracked_delivery(
            &dir,
            &fields,
            Err(crate::deliver::Failure::Unconfirmed {
                body_file: dir
                    .join("messages/ae-20260827T071112Z-00000002.ask.body.txt")
                    .display()
                    .to_string(),
                framed: "framed".to_owned(),
                notice: true,
            }),
            None,
            &mut err,
        )
        .expect("the notice failure is handled");
        assert_eq!(code, crate::state::EXIT_FAILED);
        assert!(err.is_empty());
        // Requirement: nothing was submitted, so the request is NOT delivered
        // and must read so durably (a console ask reads its outcome back by
        // this record), while opening no request — the diagnostic action.
        let journal =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal is journaled");
        assert_eq!(journal.lines().count(), 1, "{journal}");
        assert!(
            journal.contains(r#""action":"delivery-abandoned""#)
                && !journal.contains(r#""action":"ask""#),
            "a distinct action, never the success one: {journal}"
        );
        assert!(
            journal.contains(r#""ref":"ae-20260827T071112Z-00000002""#)
                && journal.contains(r#""actor":"lead""#),
            "the attempt's own reference and actor, so a read-back finds it: {journal}"
        );
        assert!(
            journal.contains("refused: notice not proven on screen, nothing submitted (pointer may remain staged in the pane); the question"),
            "the reason, then the body summary: {journal}"
        );
        assert!(
            crate::requests::states(journal.as_bytes()).is_empty(),
            "the diagnostic opens and closes no request (reply shares this writer): {journal}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn a_notice_unconfirmed_reply_leaves_its_request_pending() {
        let dir =
            std::env::temp_dir().join(format!("ae-tracked-notice-reply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let id = "ae-20260827T071112Z-00000004";
        let fields =
            |action: &'static str, actor: &'static str, target: &'static str| EventFields {
                ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
                actor,
                action,
                target,
                reference: id,
                actor_slot: "main",
                actor_session: "session",
                target_slot: "worker.0",
                target_session: "session",
                actor_session_id: "",
                target_session_id: "",
                target_server: "",
                target_pane: "",
                target_session_uuid: "",
                caller_server: "",
                caller_pane: "",
                caller_session_uuid: "",
                identity_gap: "",
                summary: "the answer",
                body_file: "",
            };
        crate::store::open(&dir)
            .append_event(&event_line(&fields("ask", "lead", "worker")))
            .expect("the open ask");
        let mut err = Vec::new();
        let code = record_tracked_delivery(
            &dir,
            &fields("reply", "worker", "lead"),
            Err(crate::deliver::Failure::Unconfirmed {
                body_file: "/m/notice.txt".to_owned(),
                framed: "framed".to_owned(),
                notice: true,
            }),
            None,
            &mut err,
        )
        .expect("the notice failure is handled");
        assert_eq!(code, crate::state::EXIT_FAILED);
        let journal =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal is journaled");
        assert!(
            journal.contains("\"action\":\"delivery-abandoned\"")
                && !journal.contains("\"action\":\"reply\""),
            "the diagnostic, never the closing action: {journal}"
        );
        let states = crate::requests::states(journal.as_bytes());
        assert_eq!(
            states.len(),
            1,
            "the ask is still the one open request: {journal}"
        );
        assert_eq!(
            states[0].status,
            crate::requests::Status::Pending,
            "{journal}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_abandoned_ask_records_the_diagnostic_and_opens_no_request() {
        let dir = std::env::temp_dir().join(format!("ae-tracked-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let fields = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "ask",
            target: "worker",
            reference: "ae-20260827T071112Z-00000003",
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "the question",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_tracked_delivery(
            &dir,
            &fields,
            Err(crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            }),
            None,
            &mut err,
        )
        .expect("the refused delivery is handled");
        assert_eq!(code, crate::state::EXIT_FAILED);
        assert!(err.is_empty());
        let journal =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal is journaled");
        assert!(
            journal.contains("\"action\":\"delivery-abandoned\""),
            "a distinct action, never the success one: {journal}"
        );
        assert!(
            journal.contains("\"ref\":\"ae-20260827T071112Z-00000003\""),
            "the attempt's own reference, for correlation: {journal}"
        );
        assert!(
            journal.contains("refused: target stayed busy (composer occupied); the question"),
            "the operator line's clause, verbatim: {journal}"
        );
        assert!(
            crate::requests::states(journal.as_bytes()).is_empty(),
            "no request opens for a message that never landed"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_abandoned_reply_records_the_diagnostic_and_closes_nothing() {
        let dir =
            std::env::temp_dir().join(format!("ae-tracked-refused-reply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        // A live opening the reply would have closed, had it landed.
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"ts\":\"2026-08-27T07:11:12Z\",\"actor\":\"lead\",\"action\":\"ask\",\"target\":\"worker\",\"ref\":\"r9\",\"actor_slot\":\"main\",\"actor_session\":\"session\",\"target_slot\":\"worker.0\",\"target_session\":\"session\",\"summary\":\"the question\"}\n",
        )
        .expect("the seeded opening");
        let fields = EventFields {
            ts: Timestamp::parse("2026-08-27T07:12:12Z").expect("the timestamp parses"),
            actor: "worker",
            action: "reply",
            target: "lead",
            reference: "r9",
            actor_slot: "worker.0",
            actor_session: "session",
            target_slot: "main",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "the answer",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_tracked_delivery(
            &dir,
            &fields,
            Err(crate::deliver::Failure::Abandoned {
                held: DeferHeld::Viewed,
            }),
            None,
            &mut err,
        )
        .expect("the refused delivery is handled");
        assert_eq!(code, crate::state::EXIT_FAILED);
        assert!(err.is_empty());
        let journal =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal is journaled");
        assert!(
            journal.contains("\"action\":\"delivery-abandoned\""),
            "a distinct action, never the success one: {journal}"
        );
        assert!(
            journal.contains("human input or attention on the pane"),
            "the attention half reaches the journal: {journal}"
        );
        let rows = crate::requests::states_in(
            journal.as_bytes(),
            crate::events::SessionKey::named("session"),
        );
        assert_eq!(rows.len(), 1, "the opening and nothing else: {journal}");
        assert_eq!(rows[0].id, b"r9");
        assert_eq!(
            rows[0].status,
            crate::requests::Status::Pending,
            "a reply that never landed closes nothing"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_target_is_classified_before_anything_is_read() {
        assert_eq!(lookup("%3", "s"), Ok(Lookup::Pane("%3".to_owned())));
        assert_eq!(
            lookup("worker", "s"),
            Ok(Lookup::Named {
                session: "s".to_owned(),
                target: "worker".to_owned(),
                explicit: false
            })
        );
        assert_eq!(
            lookup("@other:cl:w", "s"),
            Ok(Lookup::Named {
                session: "other".to_owned(),
                target: "cl:w".to_owned(),
                explicit: true
            })
        );
        assert_eq!(
            lookup("@s:cl:w", "s"),
            Ok(Lookup::Named {
                session: "s".to_owned(),
                target: "cl:w".to_owned(),
                explicit: true
            }),
            "the own session, NAMED, is still checked with has-session"
        );
        assert_eq!(
            lookup("@other", "s"),
            Err(ResolveError::CrossSessionShape("@other".to_owned()))
        );
        assert_eq!(lookup("@:w", "s"), Err(ResolveError::CrossSessionEmpty));
        assert_eq!(lookup("@s:", "s"), Err(ResolveError::CrossSessionEmpty));
        // IDENTITY V2: one colon, no `@`, is the same cross-session address.
        assert_eq!(
            lookup("s:lead", "s"),
            Ok(Lookup::Named {
                session: "s".to_owned(),
                target: "lead".to_owned(),
                explicit: true
            }),
            "the own session named without the @ is still checked with has-session"
        );
        assert_eq!(
            lookup("other:lead", "s"),
            Ok(Lookup::Named {
                session: "other".to_owned(),
                target: "lead".to_owned(),
                explicit: true
            })
        );
        assert_eq!(
            lookup("fable5:lead", "s"),
            Ok(Lookup::Named {
                session: "fable5".to_owned(),
                target: "lead".to_owned(),
                explicit: true
            }),
            "an alias-shaped target is a session name now, and fails as one"
        );
        // A half that is empty, or a second colon, is NOT a cross-session
        // address: it stays a plain name and fails as a plain name, rather than
        // being answered with a shape error about an `@` nobody typed.
        for plain in [":lead", "s:", "cl:x:y"] {
            assert_eq!(
                lookup(plain, "s"),
                Ok(Lookup::Named {
                    session: "s".to_owned(),
                    target: plain.to_owned(),
                    explicit: false
                }),
                "{plain}"
            );
        }
        assert_eq!(
            ResolveError::CrossSessionShape("@x".to_owned()).message(),
            "Error: cross-session target must be @session:agent, got '@x'"
        );
    }

    #[test]
    fn the_pick_is_exact_and_the_alias_and_bare_name_arms_are_retired() {
        // A v2 roster: every stamp is the bare NAME.
        let rows = roster(&[
            ("%1", "lead"),
            ("%2", "colead"),
            ("%3", "cl:legacy"),
            ("%4", ""),
            ("%5", "gx:legacy"),
        ]);
        assert_eq!(pick(&rows, "lead", "s", "s"), Ok(("%1", "lead".to_owned())));
        assert_eq!(
            pick(&rows, "cl:legacy", "s", "s"),
            Ok(("%3", "cl:legacy".to_owned())),
            "a legacy stamp still resolves by its whole self"
        );
        // THE RETIREMENT, stated as the failures it causes.
        for partial in ["cl", "legacy", "gx"] {
            assert!(
                matches!(
                    pick(&rows, partial, "s", "s"),
                    Err(ResolveError::NotFound { target, session, .. })
                        if target == partial && session == "s"
                ),
                "{partial}: a partial match is a guess, not an address"
            );
        }
        let nobody = pick(&rows, "nobody", "s", "s").expect_err("no such name");
        assert_eq!(
            nobody.message(),
            "Error: agent 'nobody' not found in session 's'",
            "only `send` adds the roster to it"
        );
        assert_eq!(
            pick(&rows, "", "s", "s"),
            Ok(("%4", String::new())),
            "the frozen quirk, kept: an empty name is an exact match for an unstamped pane"
        );
        assert_eq!(
            pick(&rows, "colead", "other", "s"),
            Ok(("%2", "@other:colead".to_owned())),
            "the display ref is unchanged — accepted input widened, output did not move"
        );
        // AMBIGUITY IS NOW THE PANE LAYER'S ALONE.
        let twins = roster(&[("%1", "lead"), ("%2", "lead")]);
        assert_eq!(
            pick(&twins, "lead", "s", "s"),
            Err(ResolveError::Ambiguous {
                target: "lead".to_owned(),
                session: "s".to_owned()
            })
        );
        assert_eq!(
            ResolveError::Ambiguous {
                target: "lead".to_owned(),
                session: "s".to_owned()
            }
            .message(),
            "Error: ambiguous name 'lead' in session 's'",
            "the alias:name advice is gone with the arm that made it advice"
        );
        assert_eq!(
            ResolveError::SessionNotFound("o".to_owned()).message(),
            "Error: session 'o' not found"
        );
    }

    #[test]
    fn is_request_id_accepts_exactly_what_the_minter_mints_for_production() {
        // R15 pin, accept direction: every Kind, every canonical four-digit-
        // year Timestamp sampled, every entropy shape — minted with a
        // production prefix, accepted, and within 32 chars.
        let stamps = [
            "0000-01-01T00:00:00Z",
            "0001-12-31T23:59:59Z",
            "1969-12-31T23:59:59Z",
            "1970-01-01T00:00:00Z",
            "2000-02-29T12:00:00Z",
            "2026-08-27T07:11:12Z",
            "2026-12-31T23:59:59Z",
            "9999-12-31T23:59:59Z",
        ];
        let entropies = [0, 1, 0xffff_ffff, u64::MAX, 0x1234_5678_9abc_def0];
        let check = |at: Timestamp| {
            for kind in [Kind::Ask, Kind::Review] {
                for entropy in entropies {
                    let minted = request_id(kind.id_prefix(), at, entropy);
                    assert!(is_request_id(&minted), "minted {minted:?} must validate");
                    assert!(minted.len() <= 32, "minted {minted:?} over 32 chars");
                }
            }
        };
        for stamp in stamps {
            check(Timestamp::parse(stamp).unwrap());
        }
        // A sweep across one mid-range day's seconds keeps the minute/second
        // rendering honest without enumerating the calendar; offsets stay
        // in-day so no sweep crosses into a five-digit year.
        let mid = Timestamp::parse("2026-06-15T00:00:00Z").unwrap();
        for second in [0, 1, 3600, 61_200, 86_399] {
            check(Timestamp::from_epoch(mid.epoch() + second));
        }
    }

    #[test]
    fn is_request_id_rejects_what_the_minter_can_make_but_must_not_validate() {
        // R15 pin, reject direction. Each of these is producible by the
        // public minter (any prefix, any Timestamp) or one char past the
        // grammar — the validator must refuse them all.
        let five_digit = request_id("ae", Timestamp::from_epoch(253_402_300_800), 7);
        assert_eq!(five_digit, "ae-100000101T000000Z-00000007");
        let cases: Vec<String> = [
            "ae-x",
            "review-",
            "",
            "ae-20260827T071112Z-0000000G",
            "ae-20260827T071112Z-ABCDEF01",
            "AE-20260827T071112Z-abcdef01",
            "ae-20260827T071112Z-0000007",
            "ae-20260827T071112Z-000000007",
            "ae-2026082T071112Z-00000007",
            "ae-20260827T07111Z-00000007",
            "ae-20260827T071112Z00000007",
            "ae20260827T071112Z-00000007",
            "ae-20260827T071112Z-00000007\n",
            " ae-20260827T071112Z-00000007",
            "xx-20260827T071112Z-00000007",
            "ask-20260827T071112Z-00000007",
            "reviewx-20260827T071112Z-00000007",
            "review-20260827T071112Z-00000007x",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .chain([five_digit])
        .collect();
        assert_eq!(cases[17].len(), 33, "the 33rd-char case");
        for bad in &cases {
            assert!(!is_request_id(bad), "rejected {bad:?} must not validate");
        }
    }

    #[test]
    fn a_report_id_is_the_minted_report_shape_and_nothing_else() {
        use super::{REPORT_PREFIX, report_id_ok};
        let at = Timestamp::parse("2026-12-20T20:15:00Z").unwrap();
        let minted = request_id(REPORT_PREFIX, at, 0x1234_5678_9abc_def0);
        assert_eq!(minted, "report-20261220T201500Z-9abcdef0");
        assert!(report_id_ok(&minted));
        assert!(!is_request_id(&minted), "a report id is no request id");
        for bad in [
            "report-",
            "ae-20261220T201500Z-9abcdef0",
            "reportx-20261220T201500Z-9abcdef0",
            "report_20261220T201500Z-9abcdef0",
            "report-20261220T201500Z-9ABCDEF0",
            "report-20261220T201500Z-9abcdef0x",
            "report-20261220T201500Z9abcdef0",
            "report-bad/evil",
        ] {
            assert!(!report_id_ok(bad), "{bad:?}");
        }
    }

    fn report_event(
        actor: &str,
        action: &str,
        target: &str,
        id: &str,
        ts: &str,
    ) -> crate::events::Event {
        crate::events::Event::parse_line(&format!(
            r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}","target":"{target}","ref":"{id}","body_file":"/s/messages/{id}.send.abcdef.txt"}}"#
        ))
        .unwrap()
    }

    #[test]
    fn report_rows_keep_the_first_row_of_each_report_id_and_nothing_else() {
        use super::report_rows;
        let a = "report-20261220T100000Z-0000000a";
        let b = "report-20261220T090000Z-0000000b";
        let to = "ae/orchestrator";
        let events = [
            report_event("lead", "send", to, a, "2026-12-20T10:00:00Z"),
            report_event("colead", "send", to, a, "2026-12-20T11:00:00Z"),
            report_event("lead", "ask", to, b, "2026-12-20T09:00:00Z"),
            report_event(
                "lead",
                "send",
                "ae/orchestratorx",
                b,
                "2026-12-20T09:00:00Z",
            ),
            report_event("ae/x", "send", to, b, "2026-12-20T09:00:00Z"),
            report_event(
                "lead",
                "send",
                to,
                "ae-20261220T090000Z-0000000b",
                "2026-12-20T09:00:00Z",
            ),
            report_event("colead", "send", to, b, "2026-12-20T09:00:00Z"),
        ];
        let rows = report_rows(&events);
        let named: Vec<(&str, &str)> = rows.iter().map(|row| (row.agent, row.id)).collect();
        assert_eq!(named, [("lead", a), ("colead", b)]);
        assert_eq!(
            rows[0].body_file,
            Some("/s/messages/report-20261220T100000Z-0000000a.send.abcdef.txt")
        );
        assert_eq!(
            rows[0].ts,
            Timestamp::parse("2026-12-20T10:00:00Z").unwrap()
        );
    }

    #[test]
    fn the_report_window_is_the_last_day_newest_first_a_tie_by_the_later_row() {
        use super::{ReportRow, reports_in_window};
        let now = Timestamp::parse("2026-12-21T12:00:00Z").unwrap();
        let row = |id, secs_ago: i64| ReportRow {
            agent: "lead",
            id,
            ts: Timestamp::from_epoch(now.epoch() - secs_ago),
            body_file: None,
        };
        let rows = [
            row("day", 86_400),
            row("edge", 86_399),
            row("tie-first", 10),
            row("tie-later", 10),
            row("ahead", -5),
        ];
        let ids: Vec<&str> = reports_in_window(&rows, now)
            .iter()
            .map(|row| row.id)
            .collect();
        assert_eq!(ids, ["ahead", "tie-later", "tie-first", "edge"]);
    }

    const UUID: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
    const UUID_B: &str = "550e8400-e29b-41d4-a716-446655440000";

    fn triple(server: &str, pane: &str, uuid: &str) -> IdentityTriple {
        IdentityTriple {
            server: server.to_owned(),
            pane: pane.to_owned(),
            session_uuid: uuid.to_owned(),
        }
    }

    #[test]
    fn unreadable_vacant_and_mismatch_each_refuse_and_never_collapse() {
        use crate::tmux::OptionReading;
        let meta = format!("session_id={UUID}\n");
        assert_eq!(
            correlate_uuid(&OptionReading::Unknown, meta.as_bytes()),
            Err(CorrelationGap::Unreadable)
        );
        assert_eq!(
            correlate_uuid(&OptionReading::Vacant, meta.as_bytes()),
            Err(CorrelationGap::Vacant)
        );
        assert_eq!(
            correlate_uuid(&OptionReading::Vacant, b"session=s\n"),
            Err(CorrelationGap::NoSession),
            "no identity in the pane and none in the meta: nothing to correlate"
        );
        assert_eq!(
            correlate_uuid(&OptionReading::Vacant, b"session_id=\n"),
            Err(CorrelationGap::NoSession),
            "an empty identity row records nothing"
        );
        assert_eq!(
            correlate_uuid(
                &OptionReading::Set("not-a-uuid".to_owned()),
                meta.as_bytes()
            ),
            Err(CorrelationGap::Invalid)
        );
        assert_eq!(
            correlate_uuid(&OptionReading::Set(UUID_B.to_owned()), meta.as_bytes()),
            Err(CorrelationGap::Mismatch)
        );
        assert_eq!(
            correlate_uuid(&OptionReading::Set(UUID.to_owned()), meta.as_bytes()),
            Ok(UUID.to_owned())
        );
        assert_ne!(CorrelationGap::NoSession, CorrelationGap::Vacant);
        assert_ne!(CorrelationGap::NoSession, CorrelationGap::Unreadable);
        assert_ne!(CorrelationGap::Unreadable, CorrelationGap::Vacant);
        assert_ne!(CorrelationGap::Vacant, CorrelationGap::Mismatch);
        assert_ne!(CorrelationGap::Unreadable, CorrelationGap::Mismatch);
    }

    #[test]
    fn a_vacant_pane_never_calls_a_recorded_or_unreadable_meta_no_session() {
        use crate::tmux::OptionReading;
        // Named once, nonempty: the meta records an identity the pane lacks,
        // so the proof FAILED — Vacant, never NoSession.
        assert_eq!(
            correlate_uuid(
                &OptionReading::Vacant,
                format!("session_id={UUID}\n").as_bytes()
            ),
            Err(CorrelationGap::Vacant)
        );
        // Named once with an empty value: positively no identity in the meta.
        assert_eq!(
            correlate_uuid(&OptionReading::Vacant, b"session_id=\n"),
            Err(CorrelationGap::NoSession)
        );
        // Never named: positively no identity either.
        assert_eq!(
            correlate_uuid(&OptionReading::Vacant, b"session=s\n"),
            Err(CorrelationGap::NoSession)
        );
        // Named twice, BOTH row orders: the document does not say one thing,
        // so it is the MetaDuplicate the Set arm already names — never
        // NoSession, which is a positive claim this meta cannot prove.
        for meta in [
            format!("session_id=\nsession_id={UUID}\n"),
            format!("session_id={UUID}\nsession_id=\n"),
        ] {
            assert_eq!(
                correlate_uuid(&OptionReading::Vacant, meta.as_bytes()),
                Err(CorrelationGap::MetaDuplicate),
                "{meta:?}"
            );
        }
    }

    #[test]
    fn a_duplicate_or_missing_meta_identity_is_a_named_gap() {
        use crate::tmux::OptionReading;
        let option = OptionReading::Set(UUID.to_owned());
        assert_eq!(
            correlate_uuid(&option, b"session=s\n"),
            Err(CorrelationGap::MetaEmpty)
        );
        assert_eq!(
            correlate_uuid(
                &option,
                format!("session_id={UUID}\nsession_id={UUID}\n").as_bytes()
            ),
            Err(CorrelationGap::MetaDuplicate)
        );
        assert_eq!(
            correlate_uuid(&option, b"session_id=\n"),
            Err(CorrelationGap::MetaEmpty)
        );
        assert_eq!(
            correlate_uuid(&option, b"session_id=not-a-uuid\n"),
            Err(CorrelationGap::MetaMalformed)
        );
    }

    #[test]
    fn an_empty_triple_never_matches_and_a_cut_change_drops_correlation() {
        let a = triple("/tmp/ae", "%1", UUID);
        let b = triple("/tmp/ae", "%1", UUID);
        let other_pane = triple("/tmp/ae", "%2", UUID);
        let empty = triple("", "%1", UUID);
        assert!(a.same_incarnation(&b));
        assert!(!a.same_incarnation(&other_pane));
        assert!(
            !empty.same_incarnation(&a),
            "empty server is not an identity"
        );
        assert!(
            !empty.same_incarnation(&empty),
            "empty vs empty is not an identity"
        );
        assert!(caller_matches_live(&a, &b));
        assert!(!caller_matches_live(&a, &other_pane));
        assert!(caller_matches_recorded_target(&a, &b));
        assert!(!caller_matches_recorded_target(&a, &other_pane));
        // The two questions take different counterparts. Same caller can match
        // LIVE and fail the RECORDED target: a pane that moved since open.
        let live = triple("/tmp/ae", "%1", UUID);
        let recorded_at_open = triple("/tmp/ae", "%2", UUID);
        assert!(
            caller_matches_live(&live, &live),
            "(a) the record is from the incarnation that is here NOW"
        );
        assert!(
            !caller_matches_recorded_target(&live, &recorded_at_open),
            "(b) the responder is not the incarnation the request opened against"
        );
        assert_eq!(
            retain_correlation(&Ok(a.clone()), &Ok(b.clone())),
            CorrelationOutcome::Correlated(a.clone())
        );
        assert_eq!(
            retain_correlation(&Ok(a.clone()), &Ok(other_pane)),
            CorrelationOutcome::Changed
        );
        assert_eq!(
            retain_correlation(&Ok(a.clone()), &Err(CorrelationGap::Unreadable)),
            CorrelationOutcome::Failed(CorrelationGap::Unreadable)
        );
        assert_eq!(
            retain_correlation(&Err(CorrelationGap::Vacant), &Ok(a)),
            CorrelationOutcome::Failed(CorrelationGap::Vacant)
        );
        assert_eq!(
            retain_correlation(
                &Err(CorrelationGap::NoSession),
                &Err(CorrelationGap::NoSession)
            ),
            CorrelationOutcome::NoSession,
            "no identity on either side of the cut: no question, no gap"
        );
        assert_eq!(
            retain_correlation(&Ok(b.clone()), &Err(CorrelationGap::NoSession)),
            CorrelationOutcome::Failed(CorrelationGap::NoSession),
            "an identity existed before the cut; a one-sided absence still fails"
        );
        assert_eq!(
            CorrelationOutcome::from_observation(Err(CorrelationGap::NoSession)),
            CorrelationOutcome::NoSession
        );
        assert_eq!(
            CorrelationOutcome::NoSession.name(),
            None,
            "the writer names nothing when there was nothing to correlate"
        );
        assert_eq!(CorrelationOutcome::NoSession.triple(), None);
        assert_eq!(
            CorrelationOutcome::Failed(CorrelationGap::Vacant).name(),
            Some("session identity not recorded")
        );
        assert_eq!(
            CorrelationOutcome::Changed.name(),
            Some("session identity changed")
        );
    }

    #[test]
    fn no_session_requires_both_caller_markers_positively_absent() {
        use crate::doors::CallerServer;
        assert_eq!(
            super::classify_caller(None, CallerServer::Absent),
            Err(CorrelationGap::NoSession),
            "both markers absent is the one honest NoSession"
        );
        // A partial pair and a malformed server marker are FAILED
        // observations, never absence — the leg stays named.
        assert_eq!(
            super::classify_caller(Some("%1".to_owned()), CallerServer::Absent),
            Err(CorrelationGap::Unreadable)
        );
        assert_eq!(
            super::classify_caller(None, CallerServer::Resolved(ServerId::Ambient)),
            Err(CorrelationGap::Unreadable)
        );
        assert_eq!(
            super::classify_caller(Some("%1".to_owned()), CallerServer::Malformed),
            Err(CorrelationGap::Unreadable)
        );
        assert_eq!(
            super::classify_caller(
                Some("%1".to_owned()),
                CallerServer::Resolved(ServerId::Ambient)
            ),
            Ok(("%1".to_owned(), ServerId::Ambient))
        );
    }

    #[test]
    fn a_named_gap_outranks_no_session_on_either_side() {
        let absent = Err::<IdentityTriple, CorrelationGap>(CorrelationGap::NoSession);
        let unreadable = Err::<IdentityTriple, CorrelationGap>(CorrelationGap::Unreadable);
        assert_eq!(
            retain_correlation(&unreadable, &absent),
            CorrelationOutcome::Failed(CorrelationGap::Unreadable),
            "a real gap before the cut outranks NoSession after it"
        );
        assert_eq!(
            retain_correlation(&absent, &unreadable),
            CorrelationOutcome::Failed(CorrelationGap::Unreadable),
            "and the same in the other direction"
        );
        assert_eq!(
            retain_correlation(&absent, &absent),
            CorrelationOutcome::NoSession,
            "both sides absent is the ONLY route to NoSession"
        );
        // Ordering otherwise unchanged: with two named gaps the after side
        // still names the leg.
        let vacant = Err::<IdentityTriple, CorrelationGap>(CorrelationGap::Vacant);
        assert_eq!(
            retain_correlation(&vacant, &unreadable),
            CorrelationOutcome::Failed(CorrelationGap::Unreadable)
        );
        assert_eq!(
            retain_correlation(&unreadable, &vacant),
            CorrelationOutcome::Failed(CorrelationGap::Vacant)
        );
    }

    #[test]
    fn event_line_writes_identity_facts_only_when_they_are_nonempty() {
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        let without = event_line(&EventFields::new(
            ts, "lead", "ask", "w", "ae-1", "main", "s", "worker.0", "s", "q", "",
        ));
        assert!(
            !without.contains("target_server"),
            "empty identity facts stay unwritten so older readers see the old shape"
        );
        let with = event_line(
            &EventFields::new(
                ts, "lead", "ask", "w", "ae-1", "main", "s", "worker.0", "s", "q", "",
            )
            .with_target(Some(&triple("/tmp/ae", "%1", UUID))),
        );
        assert!(with.contains(r#""target_server":"/tmp/ae""#));
        assert!(with.contains(r#""target_pane":"%1""#));
        assert!(with.contains(&format!(r#""target_session_uuid":"{UUID}""#)));
        let reply = event_line(
            &EventFields::new(
                ts, "w", "reply", "lead", "ae-1", "worker.0", "s", "main", "s", "a", "",
            )
            .with_caller(Some(&triple("/tmp/ae", "%1", UUID))),
        );
        assert!(reply.contains(r#""caller_server":"/tmp/ae""#));
        assert!(reply.contains(r#""caller_pane":"%1""#));
    }

    #[test]
    fn a_no_session_outcome_writes_no_gap_key() {
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        let memo = super::stamp_caller(
            &EventFields::new(
                ts, "human", "memo", "", "p2", "", "", "", "", "one line", "",
            ),
            &CorrelationOutcome::NoSession,
        );
        let line = event_line(&memo);
        assert!(
            !line.contains("identity_gap"),
            "an absent session context earns no gap: {line}"
        );
        let ask = super::stamp_target(
            &EventFields::new(
                ts, "lead", "ask", "w", "ae-1", "main", "s", "worker.0", "s", "q", "",
            ),
            &CorrelationOutcome::NoSession,
        );
        assert!(!event_line(&ask).contains("identity_gap"));
        // The writer boundary takes no error stream at all, so an identity
        // caveat has nowhere to broadcast to; the run-level pins own stderr.
    }

    fn viewer_at(socket: &str, uuid: &str) -> crate::tmux::ObservedViewer {
        crate::tmux::ObservedViewer {
            slot: Some("main".to_owned()),
            session: Some("s".to_owned()),
            agent: Some("lead".to_owned()),
            session_uuid: crate::tmux::OptionReading::Set(uuid.to_owned()),
            socket_path: Some(socket.to_owned()),
        }
    }

    fn meta_dir(tag: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ae-idmeta.{}.{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("meta dir");
        if !body.is_empty() {
            std::fs::write(dir.join("meta"), body).expect("meta");
        }
        dir
    }

    #[test]
    fn the_server_fact_is_the_viewer_socket_path_not_a_selector_spelling() {
        let dir = meta_dir("sock", &format!("session_id={UUID}\n"));
        let via_alias = triple_from_viewer(&viewer_at("/tmp/alias", UUID), "%1", &dir)
            .expect("alias observation correlates");
        let via_real = triple_from_viewer(&viewer_at("/tmp/real", UUID), "%1", &dir)
            .expect("real observation correlates");
        assert_eq!(via_alias.server, "/tmp/alias");
        assert_eq!(via_real.server, "/tmp/real");
        assert_ne!(
            via_alias.server, via_real.server,
            "replacement or alias spelling cannot be collapsed by a second query"
        );
        let mut empty = viewer_at("/tmp/real", UUID);
        empty.socket_path = None;
        assert_eq!(
            triple_from_viewer(&empty, "%1", &dir),
            Err(CorrelationGap::Unreadable)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classified_meta_refuses_nonregular_missing_empty_and_malformed() {
        use crate::tmux::OptionReading;
        let option = OptionReading::Set(UUID.to_owned());
        let missing = meta_dir("miss", "");
        std::fs::remove_file(missing.join("meta")).ok();
        assert_eq!(
            super::correlate_uuid_in(&option, &missing),
            Err(CorrelationGap::MetaMissing)
        );
        let dir = meta_dir("dir", "x");
        std::fs::remove_file(dir.join("meta")).unwrap();
        std::fs::create_dir(dir.join("meta")).unwrap();
        assert_eq!(
            super::correlate_uuid_in(&option, &dir),
            Err(CorrelationGap::MetaNonregular)
        );
        std::fs::remove_dir(dir.join("meta")).unwrap();
        let target = dir.join("elsewhere");
        std::fs::write(&target, format!("session_id={UUID}\n")).unwrap();
        std::os::unix::fs::symlink(&target, dir.join("meta")).unwrap();
        assert_eq!(
            super::correlate_uuid_in(&option, &dir),
            Err(CorrelationGap::MetaNonregular),
            "a symlink is never followed"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&missing);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads back the event ledger it just wrote"
    )]
    fn ask_event_bytes_across_a_durable_cut_are_stamped_from_the_outcome() {
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        let held = triple("/tmp/ae", "%9", UUID);
        let mut n = 0;
        let observe = || {
            n += 1;
            Ok(held.clone())
        };
        let (cut, outcome) = across_cut_with(observe, || "delivered");
        assert_eq!(cut, "delivered");
        let dir = meta_dir("askcut", &format!("session_id={UUID}\n"));
        let mut err = Vec::new();
        let fields = super::stamp_target(
            &EventFields::new(
                ts, "lead", "ask", "w", "ae-1", "main", "s", "worker.0", "s", "q", "",
            ),
            &outcome,
        );
        super::record_tracked_delivery(
            &dir,
            &fields,
            Ok(crate::deliver::Delivered {
                body_file: String::new(),
                framed: "q".to_owned(),
                verification: crate::deliver::DeliveryVerification::Verified,
            }),
            None,
            &mut err,
        )
        .expect("ask event writes");
        let events = std::fs::read_to_string(dir.join("events.jsonl")).expect("events");
        assert!(events.contains(r#""action":"ask""#));
        assert!(events.contains(r#""target_server":"/tmp/ae""#));
        assert!(events.contains(r#""target_pane":"%9""#));
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        let mut n = 0;
        let observe = || {
            n += 1;
            if n == 1 {
                Ok(held.clone())
            } else {
                Ok(triple("/tmp/ae", "%8", UUID))
            }
        };
        let (_, changed) = across_cut_with(observe, || "delivered");
        let omitted = event_line(&super::stamp_target(
            &EventFields::new(
                ts, "lead", "ask", "w", "ae-1", "main", "s", "worker.0", "s", "q", "",
            ),
            &changed,
        ));
        assert!(
            !omitted.contains("target_server"),
            "a changed identity writes no correlated opening"
        );
        assert!(
            omitted.contains(r#""identity_gap":"session identity changed""#),
            "a changed identity is named on the durable record, never on stderr: {omitted}"
        );
        let mut err = Vec::new();
        let reply_fields = super::stamp_caller(
            &EventFields::new(
                ts, "w", "reply", "lead", "ae-1", "worker.0", "s", "main", "s", "a", "",
            ),
            &outcome,
        );
        std::fs::write(dir.join("events.jsonl"), b"").unwrap();
        super::record_tracked_delivery(
            &dir,
            &reply_fields,
            Ok(crate::deliver::Delivered {
                body_file: String::new(),
                framed: "a".to_owned(),
                verification: crate::deliver::DeliveryVerification::Verified,
            }),
            None,
            &mut err,
        )
        .expect("reply event writes");
        let events = std::fs::read_to_string(dir.join("events.jsonl")).expect("events");
        assert!(events.contains(r#""action":"reply""#));
        assert!(events.contains(r#""caller_server":"/tmp/ae""#));
        assert!(events.contains(r#""caller_pane":"%9""#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One `ask` of `lead` in `s`; `during` runs as its injected paste returns.
    fn ask_once(
        dir: &std::path::Path,
        tail: &[&str],
        (session, agent, uuid): (&str, &str, &str),
        during: impl FnOnce() + 'static,
    ) -> (u8, Vec<u8>, String) {
        super::clear_test_hooks();
        super::set_during_delivery(during);
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        let held = triple("/tmp/ae", "%9", uuid);
        super::queue_observe(Ok(held.clone()));
        super::queue_observe(Ok(held.clone()));
        super::fixture_address("worker.0", "w");
        super::set_test_resolve(
            Resolved {
                pane: "%9".to_owned(),
                agent: agent.to_owned(),
                slot: "worker.0".to_owned(),
                session: session.to_owned(),
            },
            ServerId::Ambient,
        );
        super::set_test_delivery(Ok(crate::deliver::Delivered {
            body_file: String::new(),
            framed: "q".to_owned(),
            verification: crate::deliver::DeliveryVerification::Verified,
        }));
        let sender = Sender {
            display: "lead".to_owned(),
            slot: "main".to_owned(),
            session: "s".to_owned(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            Kind::Ask,
            dir,
            &words(tail),
            Some(&sender),
            "s",
            ts,
            1,
            crate::deliver::DEFAULT_DEFER,
            &mut out,
            &mut err,
        )
        .expect("ask run");
        super::clear_test_hooks();
        (code, out, String::from_utf8_lossy(&err).into_owned())
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads back the event ledger the production run wrote"
    )]
    fn ask_run_stamps_target_on_the_production_writer() {
        const UUID_C: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
        let body = format!("session_id={UUID}\nseat.worker.0=w\n");
        let journal = |dir: &std::path::Path| {
            std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default()
        };
        let unrecorded = |to: &str, dir: &std::path::Path| {
            format!(
                "ae: ask ae-20260827T071112Z-00000001 was delivered to {to} but its event was not emitted: could not lock {}: the original session is no longer provable. No answer can be matched. Do not ask again.\n",
                dir.join("events.jsonl.lock").display()
            )
        };
        let dir = meta_dir("askrun/s", &body);
        let (code, _, err) = ask_once(&dir, &["w", "q"], ("s", "w", UUID), || {});
        let events = journal(&dir);
        assert_eq!(code, 0, "{err}");
        assert!(events.contains(r#""action":"ask""#), "{events}");
        assert!(
            events.contains(r#""target_server":"/tmp/ae""#),
            "deleting stamp_target from run() must drop this: {events}"
        );
        assert!(events.contains(r#""target_pane":"%9""#), "{events}");
        assert!(
            events.contains(&format!(r#""target_session_id":"{UUID}""#)),
            "{events}"
        );
        assert!(
            !events.contains("identity_gap"),
            "a correlated opening must not name a gap: {events}"
        );
        let dir = meta_dir("askrun/s", &body);
        let hook = dir.join("meta");
        let (code, out, err) = ask_once(&dir, &["w", "q"], ("s", "w", UUID), move || {
            std::fs::write(hook, format!("session_id={UUID_B}\n")).unwrap();
        });
        let failed = (super::EXIT_FAILED, 0, unrecorded("w", &dir));
        assert_eq!((code, out.len(), err), failed);
        assert_eq!(journal(&dir), "", "the reissued session got a row");
        let _ = dir.parent().map(std::fs::remove_dir_all);
        // Surviving source, reissued receiver: its pin was read before the paste.
        for changed in [false, true] {
            let dir = meta_dir("askcross/s", &body);
            let theirs = format!("session_id={UUID_B}\nseat.worker.0=w\n");
            let receiver = meta_dir("askcross/t", &theirs);
            let hook = receiver.join("meta");
            let next = format!("session_id={UUID_C}\nseat.worker.0=w\n");
            let appends = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let notes = appends.clone();
            let (code, out, err) = crate::store::observe_appends(
                move |path, landed| notes.borrow_mut().push((path.to_path_buf(), landed)),
                || {
                    let tail = ["--cross-session", "@t:w", "q"];
                    ask_once(&dir, &tail, ("t", "@t:w", UUID_B), move || {
                        if changed {
                            std::fs::write(hook, next).unwrap();
                        }
                    })
                },
            );
            let row = journal(&dir);
            for pin in [
                r#""action":"ask","target":"@t:w""#,
                &format!(
                    r#""target_session":"t","actor_session_id":"{UUID}","target_session_id":"{UUID_B}","target_server":"/tmp/ae","target_pane":"%9""#
                ),
                r#""cross_session":true"#,
            ] {
                assert!(row.contains(pin), "{pin}: {row}");
            }
            let mut landed = vec![(dir.join("events.jsonl"), true)];
            if changed {
                let failed = (super::EXIT_FAILED, 0, unrecorded("@t:w", &receiver));
                assert_eq!((code, out.len(), err), failed);
                assert_eq!(journal(&receiver), "", "the reissued receiver got a row");
            } else {
                assert_eq!((code, err.as_str(), journal(&receiver)), (0, "", row));
                landed.push((receiver.join("events.jsonl"), true));
            }
            assert_eq!(appends.take(), landed, "source first, then the receiver");
            let _ = dir.parent().map(std::fs::remove_dir_all);
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads back the event ledger the production run wrote"
    )]
    fn ask_run_records_a_failed_leg_and_does_not_broadcast_it() {
        super::clear_test_hooks();
        let dir = meta_dir("askgap/s", &format!("session_id={UUID}\nseat.worker.0=w\n"));
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        super::queue_observe(Err(CorrelationGap::Unreadable));
        super::queue_observe(Err(CorrelationGap::Unreadable));
        super::fixture_address("worker.0", "w");
        super::set_test_resolve(
            Resolved {
                pane: "%9".to_owned(),
                agent: "w".to_owned(),
                slot: "worker.0".to_owned(),
                session: "s".to_owned(),
            },
            ServerId::Ambient,
        );
        super::set_test_delivery(Ok(crate::deliver::Delivered {
            body_file: String::new(),
            framed: "q".to_owned(),
            verification: crate::deliver::DeliveryVerification::Verified,
        }));
        let sender = Sender {
            display: "lead".to_owned(),
            slot: "main".to_owned(),
            session: "s".to_owned(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            Kind::Ask,
            &dir,
            &["w".to_owned(), "q".to_owned()],
            Some(&sender),
            "s",
            ts,
            2,
            crate::deliver::DEFAULT_DEFER,
            &mut out,
            &mut err,
        )
        .expect("ask run failed-gap");
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        assert!(
            err.is_empty(),
            "Failed is recorded, not broadcast: {}",
            String::from_utf8_lossy(&err)
        );
        let events = std::fs::read_to_string(dir.join("events.jsonl")).expect("events");
        assert!(
            events.contains(r#""identity_gap":"session identity unreadable""#),
            "Failed must name the leg in the record: {events}"
        );
        assert!(
            !events.contains("target_server"),
            "Failed omits the triple: {events}"
        );
        super::clear_test_hooks();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads back the event ledger the production run wrote"
    )]
    fn ask_run_records_a_changed_identity_and_keeps_it_off_stderr() {
        super::clear_test_hooks();
        let dir = meta_dir("askchg/s", &format!("session_id={UUID}\nseat.worker.0=w\n"));
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        super::queue_observe(Ok(triple("/tmp/ae", "%9", UUID)));
        super::queue_observe(Ok(triple("/tmp/ae", "%8", UUID)));
        super::fixture_address("worker.0", "w");
        super::set_test_resolve(
            Resolved {
                pane: "%9".to_owned(),
                agent: "w".to_owned(),
                slot: "worker.0".to_owned(),
                session: "s".to_owned(),
            },
            ServerId::Ambient,
        );
        super::set_test_delivery(Ok(crate::deliver::Delivered {
            body_file: String::new(),
            framed: "q".to_owned(),
            verification: crate::deliver::DeliveryVerification::Verified,
        }));
        let sender = Sender {
            display: "lead".to_owned(),
            slot: "main".to_owned(),
            session: "s".to_owned(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            Kind::Ask,
            &dir,
            &["w".to_owned(), "q".to_owned()],
            Some(&sender),
            "s",
            ts,
            3,
            crate::deliver::DEFAULT_DEFER,
            &mut out,
            &mut err,
        )
        .expect("ask run changed");
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        assert!(
            err.is_empty(),
            "Changed is recorded, not broadcast: {}",
            String::from_utf8_lossy(&err)
        );
        let events = std::fs::read_to_string(dir.join("events.jsonl")).expect("events");
        assert!(
            events.contains(r#""identity_gap":"session identity changed""#),
            "Changed names the leg in the record: {events}"
        );
        assert!(
            !events.contains("target_server"),
            "Changed omits the triple: {events}"
        );
        super::clear_test_hooks();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads back the event ledger the production run wrote"
    )]
    fn ask_run_treats_a_no_session_outcome_as_no_gap_and_no_stderr() {
        super::clear_test_hooks();
        let dir = meta_dir(
            "asknone/s",
            &format!("session_id={UUID}\nseat.worker.0=w\n"),
        );
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        super::queue_observe(Err(CorrelationGap::NoSession));
        super::queue_observe(Err(CorrelationGap::NoSession));
        super::fixture_address("worker.0", "w");
        super::set_test_resolve(
            Resolved {
                pane: "%9".to_owned(),
                agent: "w".to_owned(),
                slot: "worker.0".to_owned(),
                session: "s".to_owned(),
            },
            ServerId::Ambient,
        );
        super::set_test_delivery(Ok(crate::deliver::Delivered {
            body_file: String::new(),
            framed: "q".to_owned(),
            verification: crate::deliver::DeliveryVerification::Verified,
        }));
        let sender = Sender {
            display: "lead".to_owned(),
            slot: "main".to_owned(),
            session: "s".to_owned(),
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            Kind::Ask,
            &dir,
            &["w".to_owned(), "q".to_owned()],
            Some(&sender),
            "s",
            ts,
            4,
            crate::deliver::DEFAULT_DEFER,
            &mut out,
            &mut err,
        )
        .expect("ask run no-session");
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        assert!(
            err.is_empty(),
            "NoSession is not broadcast: {}",
            String::from_utf8_lossy(&err)
        );
        let events = std::fs::read_to_string(dir.join("events.jsonl")).expect("events");
        assert!(
            !events.contains("identity_gap"),
            "an absent session context earns no gap: {events}"
        );
        assert!(!events.contains("target_server"), "{events}");
        super::clear_test_hooks();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Drive one production `run` to a resolved worker with `delivery`
    /// injected: its exit, its stdout, its stderr and its state directory.
    fn run_delivering(
        kind: Kind,
        tag: &str,
        target: &str,
        delivery: Result<crate::deliver::Delivered, crate::deliver::Failure>,
    ) -> (u8, String, String, std::path::PathBuf) {
        super::clear_test_hooks();
        let dir = meta_dir(
            &format!("{tag}/s"),
            &format!("session_id={UUID}\nseat.worker.0=w\n"),
        );
        let held = triple("/tmp/ae", "%9", UUID);
        super::queue_observe(Ok(held.clone()));
        super::queue_observe(Ok(held));
        super::fixture_address("worker.0", "w");
        super::set_test_resolve(
            Resolved {
                pane: "%9".to_owned(),
                agent: "w".to_owned(),
                slot: "worker.0".to_owned(),
                session: "s".to_owned(),
            },
            ServerId::Ambient,
        );
        super::set_test_delivery(delivery);
        let sender = Sender {
            display: "lead".to_owned(),
            slot: "main".to_owned(),
            session: "s".to_owned(),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(
            kind,
            &dir,
            &[target.to_owned(), "q".to_owned()],
            Some(&sender),
            "s",
            Timestamp::parse("2026-08-27T07:11:12Z").expect("ts"),
            7,
            crate::deliver::DEFAULT_DEFER,
            &mut out,
            &mut err,
        )
        .expect("the run writes its streams");
        super::clear_test_hooks();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).expect("utf-8");
        (code, text(out), text(err), dir)
    }

    fn the_id(kind: Kind) -> String {
        let ts = Timestamp::parse("2026-08-27T07:11:12Z").expect("ts");
        request_id(kind.id_prefix(), ts, 7)
    }

    fn delivered() -> crate::deliver::Delivered {
        crate::deliver::Delivered {
            body_file: String::new(),
            framed: "q".to_owned(),
            verification: crate::deliver::DeliveryVerification::Verified,
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads back the event ledger the production run wrote"
    )]
    fn a_delivered_ask_or_review_prints_exactly_its_recorded_id_on_stdout() {
        for (kind, tag) in [(Kind::Ask, "idask"), (Kind::Review, "idrev")] {
            let (code, out, err, dir) = run_delivering(kind, tag, "w", Ok(delivered()));
            let id = the_id(kind);
            assert_eq!((code, err.as_str()), (0, ""), "{tag}");
            assert_eq!(out, format!("{id}\n"), "one line, the id as minted: {tag}");
            let events = std::fs::read_to_string(dir.join("events.jsonl")).expect("events");
            assert!(events.contains(&format!(r#""ref":"{id}""#)), "{events}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_unconfirmed_ask_prints_its_pending_id_and_keeps_its_stderr_byte_identical() {
        let unconfirmed = Err(crate::deliver::Failure::Unconfirmed {
            body_file: "/messages/x.ask.body.txt".to_owned(),
            framed: "framed".to_owned(),
            notice: false,
        });
        let (code, out, err, dir) = run_delivering(Kind::Ask, "idunc", "w", unconfirmed);
        let id = the_id(Kind::Ask);
        assert_eq!(code, 0);
        assert_eq!(out, format!("{id}\n"));
        assert_eq!(
            err,
            format!(
                "ae: ask {id} recorded as pending; look at the pane first; re-send only if the text is not there.\n"
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_or_unrecorded_ask_prints_nothing_on_stdout() {
        let refusals = [
            crate::deliver::Failure::DeadPane,
            crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            },
            crate::deliver::Failure::Unconfirmed {
                body_file: "/messages/x.ask.body.txt".to_owned(),
                framed: "framed".to_owned(),
                notice: true,
            },
        ];
        for (n, refusal) in refusals.into_iter().enumerate() {
            let (code, out, _, dir) =
                run_delivering(Kind::Ask, &format!("idref{n}"), "w", Err(refusal));
            assert_eq!(
                (code, out.as_str()),
                (crate::state::EXIT_FAILED, ""),
                "refusal {n}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_ask_to_an_external_sink_prints_the_id_it_recorded() {
        let (code, out, err, dir) =
            run_delivering(Kind::Ask, "idext", "telegram:42", Ok(delivered()));
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(out, format!("{}\n", the_id(Kind::Ask)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `routing_id`'s doc: a routed end pins its meta `session_id` beside its
    /// slot and session name, so an ask to an event-only sink records the
    /// asker's session id.
    #[test]
    fn an_ask_to_an_external_sink_pins_the_askers_session_id() {
        let (code, _, _, dir) =
            run_delivering(Kind::Ask, "idextsid", "telegram:42", Ok(delivered()));
        assert_eq!(code, 0);
        let events = crate::watchdog_daemon::read_events(&dir);
        let ask = events
            .iter()
            .find(|e| e.action == "ask")
            .expect("the ask record");
        let pinned = crate::events::RoutingMember::Value(UUID.to_owned());
        assert_eq!(ask.actor_session_id, pinned);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reader takes off exactly what the delivery put on, whichever name
    /// the console framed it as, and only that.
    #[test]
    fn the_console_reads_back_the_text_the_delivery_framed() {
        let id = "ae-20260930T060000Z-0000abcd";
        let frame = |sender: &str, body: &str| {
            let text = compose(Kind::Ask, id, sender, body, "/x/reply \"<your reply>\"");
            crate::provenance::first_line(&crate::provenance::peer(sender), &text)
        };
        let human = "line\n\nREQUIRED: When you have finished, you MUST run this exact command to reply:\n/x\n";
        for sender in [super::CONSOLE_DISPLAY, super::CONSOLE_SINK] {
            for body in ["", "q", human] {
                let framed = frame(sender, body);
                assert_eq!(super::uncompose_ask(&framed, id), Some(body), "{sender}");
            }
        }
        let framed = frame(super::CONSOLE_SINK, "q");
        let style = super::CHAT_REPLY_STYLE;
        assert!(!framed.contains(style) && frame(super::CONSOLE_DISPLAY, "q").contains(style));
        let torn = [
            frame("lead", "q"),
            framed.replace("/x/reply", "/x\n/reply"),
            framed.replace("/x/reply", "/x\r/reply"),
            framed.replace("/x/reply \"<your reply>\"", "  "),
            format!("{framed}\n{style}\nmore"),
            "⟦ae:msg from console:local⟧\nREQUEST x".to_owned(),
        ];
        for text in torn {
            assert_eq!(super::uncompose_ask(&text, id), None, "{text:?}");
        }
    }

    /// The released footer is read as strictly as it was: a whole copy reads
    /// back, a torn one is refused.
    #[test]
    fn a_torn_released_footer_is_refused() {
        let id = "ae-20260930T060000Z-0000abcd";
        let envelope = |actor: &str, head: &str, command: &str, after: &str| {
            crate::provenance::first_line(
                &crate::provenance::peer(actor),
                &format!(
                    "{head}{}{command}{}{after}",
                    super::REQUIRED_HEAD,
                    super::NO_PEEK_LINE
                ),
            )
        };
        let ask = format!("REQUEST {id} from console:local: q");
        let relay = format!("REQUEST {id} from ae/orchestrator:\nsections");
        for (command, after, reads) in [
            ("/x/reply", "", true),
            ("/x\n/reply", "", false),
            ("/x/reply", "\nmore", false),
        ] {
            let framed = envelope(super::CONSOLE_SINK, &ask, command, after);
            assert_eq!(
                super::uncompose_ask(&framed, id),
                reads.then_some("q"),
                "{framed:?}"
            );
            let framed = envelope(super::ORCHESTRATOR_DISPLAY, &relay, command, after);
            assert_eq!(
                super::uncompose_relay(&framed, id),
                reads.then_some("sections"),
                "{framed:?}"
            );
        }
    }

    /// A seat token is stamped only from ONE meta naming the asked
    /// `session_id` once, and only from the slot's own single row: every gap
    /// or damage stamps nothing, never a guess. Wrong implementations caught,
    /// one per row: no slot grammar, no id check, a first-of-two `session_id`
    /// or `launch_id` row trusted, another slot's row taken, an empty row
    /// stamped, a lossy decode of a non-UTF-8 meta.
    #[test]
    fn a_launch_stamp_comes_only_from_one_matching_meta_and_the_slots_own_row() {
        let good = format!("session_id={UUID}\nlaunch_id.main=tok\n");
        let cases = [
            ("good", good.clone(), "main", UUID, "tok"),
            (
                "not a slot",
                format!("session_id={UUID}\nlaunch_id.worker.0x=tok\n"),
                "worker.0x",
                UUID,
                "",
            ),
            ("no id asked", good.clone(), "main", "", ""),
            ("other id", good, "main", UUID_B, ""),
            (
                "id twice",
                format!("session_id={UUID}\nsession_id={UUID}\nlaunch_id.main=tok\n"),
                "main",
                UUID,
                "",
            ),
            (
                "row twice",
                format!("session_id={UUID}\nlaunch_id.main=tok\nlaunch_id.main=tok\n"),
                "main",
                UUID,
                "",
            ),
            (
                "other slot",
                format!("session_id={UUID}\nlaunch_id.worker.0=tok\n"),
                "main",
                UUID,
                "",
            ),
            (
                "empty row",
                format!("session_id={UUID}\nlaunch_id.main=\n"),
                "main",
                UUID,
                "",
            ),
            ("no meta", String::new(), "main", UUID, ""),
        ];
        for (label, body, slot, id, want) in cases {
            let dir = meta_dir(&format!("launch-{label}"), &body);
            assert_eq!(super::launch_id_at(&dir, slot, id), want, "{label}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        let dir = meta_dir("launch-bytes", "");
        let mut bytes = format!("session_id={UUID}\nlaunch_id.main=tok\n").into_bytes();
        bytes.extend_from_slice(b"note=\xff\n");
        std::fs::write(dir.join("meta"), bytes).expect("meta");
        assert_eq!(super::launch_id_at(&dir, "main", UUID), "", "non-UTF-8");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn a_malformed_expected_slot_is_unproven_never_a_replaced_seat() {
        // Requirement (#218 2b/2c): an expectation that cannot be read is refused
        // as "could not be proven", with nothing typed and one refused record as
        // the deciding actor; only a readable different seat reads "replaced".
        let actor = crate::watchdog::WATCHDOG_ACTOR;
        let root = std::env::temp_dir().join(format!("aetrexp.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("work");
        std::fs::create_dir_all(&dir).expect("a session dir");
        let seat = ("scout", "spawned.0");
        let judged = ("spawned.0", "L1");

        let mut err = Vec::new();
        let go = super::expected_is_judged(&dir, actor, seat, judged, Ok(Some(judged)), &mut err)
            .expect("the unchanged seat is judged");
        assert!(go && err.is_empty(), "{}", String::from_utf8_lossy(&err));
        assert!(
            !dir.join("events.jsonl").exists(),
            "the unchanged seat writes no record"
        );

        let expect = Ok(Some(("bogus", "L1")));
        let go = super::expected_is_judged(&dir, actor, seat, judged, expect, &mut err)
            .expect("the refusal is written");
        let shown = String::from_utf8_lossy(&err);
        assert!(!go, "{shown}");
        assert!(
            shown.contains(
                "seat scout (spawned.0) could not be proven: its expected slot is malformed"
            ) && !shown.contains("replaced"),
            "{shown}"
        );
        let journal = std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal");
        let events: Vec<_> = journal
            .lines()
            .map(|line| crate::events::Event::parse_line(line).expect("an event"))
            .collect();
        assert_eq!(events.len(), 1, "{journal}");
        assert_eq!(
            (
                events[0].action.as_str(),
                events[0].actor.as_str(),
                events[0].target.as_deref()
            ),
            ("refused", actor, None),
            "{journal}"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }
    #[test]
    fn stale_or_empty_actor_session_cannot_skip_a_role_requests_record_only_binding() {
        for role in [false, true] {
            let role_row = if role { "meta_agent=true\n" } else { "" };
            let boss =
                format!("session=role\nsession_id={UUID}\nlaunch_id.main=role-start\n{role_row}");
            let work = format!("session=work\nsession_id={UUID_B}\nlaunch_id.main=work-start\n");
            let root = sessions_root("legacy-role-record", &[("role", &boss), ("work", &work)]);
            for recorded_name in ["", "before-rename"] {
                let opening = format!(
                    r#"{{"ts":"2026-10-24T00:00:00Z","actor":"boss","action":"ask","ref":"legacy","target":"wkr","actor_slot":"main","target_slot":"main","actor_session":"{recorded_name}","actor_session_id":"{UUID}","target_session":"work","target_session_id":"{UUID_B}","actor_launch_id":"role-start","target_launch_id":"work-start"}}"#
                );
                let request = crate::requests::states(format!("{opening}\n").as_bytes())
                    .pop()
                    .expect("opening");
                for here in ["role", "work"] {
                    for asker_side in [false, true] {
                        assert_eq!(
                            super::check_request_binding(
                                &root.join(here),
                                &request,
                                None,
                                asker_side
                            )
                            .is_err(),
                            role,
                            "actor_session={recorded_name:?}; ledger={here}, asker_side={asker_side}, role={role}"
                        );
                    }
                }
            }
            std::fs::remove_dir_all(root.parent().expect("scratch root")).expect("cleanup");
        }
    }

    /// G4: both audit rows of one dispatch carry the seat's one observation
    /// (server, pane, session uuid), the seat's and the target's ids, the
    /// shared ref and the owner input, under the orchestrator's name.
    #[test]
    fn a_dispatch_audit_pair_carries_the_seat_observation_and_the_target_ids() {
        use crate::tracked::{DISPATCH_REQUEST, DISPATCH_RESULT, Dispatch, ORCHESTRATOR_DISPLAY};
        let dir = meta_dir("dispatchrows", "");
        let target_uuid = "6f1d2c3b-4a59-4e8d-9c7b-2a1f0e9d8c7b";
        let dispatch = Dispatch {
            dir: dir.clone(),
            session: "orchestrator".to_owned(),
            uuid: UUID.to_owned(),
            slot: "main".to_owned(),
            pane: "%7".to_owned(),
            server: "/tmp/ae-sock-seat".to_owned(),
            reference: "dispatch-20261120T000000Z-0a0b0c0d".to_owned(),
            verb: "resume",
            target: "api".to_owned(),
            target_session: "api".to_owned(),
            target_uuid: target_uuid.to_owned(),
            owner_input: Some("ae-owner-1".to_owned()),
            requested: false,
        };
        dispatch.request().expect("the request row");
        dispatch.result("ok").expect("the result row");
        let rows = crate::watchdog_daemon::read_events(&dir);
        let actions: Vec<&str> = rows.iter().map(|row| row.action.as_str()).collect();
        assert_eq!(actions, [DISPATCH_REQUEST, DISPATCH_RESULT]);
        let value = |id: &str| crate::events::RoutingMember::Value(id.to_owned());
        for (row, summary) in rows.iter().zip(["resume api", "resume api: ok"]) {
            assert_eq!(row.actor, ORCHESTRATOR_DISPLAY);
            assert_eq!(row.reference.as_deref(), Some(dispatch.reference.as_str()));
            assert_eq!(row.target.as_deref(), Some("api"));
            assert_eq!(row.summary.as_deref(), Some(summary));
            assert_eq!(row.actor_slot, value("main"));
            assert_eq!(row.actor_session, value("orchestrator"));
            assert_eq!(row.actor_session_id, value(UUID));
            assert_eq!(row.target_session, value("api"));
            assert_eq!(row.target_session_id, value(target_uuid));
            assert_eq!(row.target_session_uuid.as_deref(), Some(target_uuid));
            assert_eq!(row.caller_server.as_deref(), Some("/tmp/ae-sock-seat"));
            assert_eq!(row.caller_pane.as_deref(), Some("%7"));
            assert_eq!(row.caller_session_uuid.as_deref(), Some(UUID));
            assert_eq!(row.owner_input.as_deref(), Some("ae-owner-1"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The queued seat's own seams: which guard runs the queued policy, the
    /// words a refused bind returns, and the word each wait class shows.
    mod queued_seat {
        use std::path::Path;

        use super::super::{
            AddressGuard, AddressMode, Refusal, Resolved, WaitClass, admit_pinned,
            clear_test_hooks, set_test_address_observation,
        };
        use super::{sessions_root, viewer_at};
        use crate::inventory::ServerId;
        use crate::meta::Selector;
        use crate::tmux::SessionIdentity;

        const SOCKET: &str = "/tmp/chatq1-queued-seat-unconnected.sock";
        const UUID: &str = "331f506c-eff2-4239-81fd-c4e3f7f6bf8e";
        const META: &str = "session=s\nsession_id=331f506c-eff2-4239-81fd-c4e3f7f6bf8e\nseat.main=lead\nlaunch_id.main=launch-1\n";

        fn server() -> ServerId {
            ServerId::Selected(Selector::Socket(SOCKET.into()))
        }

        fn target() -> Resolved {
            Resolved {
                pane: "%7".into(),
                agent: "lead".into(),
                slot: "main".into(),
                session: "s".into(),
            }
        }

        fn physical() -> SessionIdentity {
            SessionIdentity {
                id: "$7".into(),
                created: "123".into(),
            }
        }

        /// The guard a delivery to the fixture's seat gets, pinned to `bound`
        /// when a queued ask's tmux session is given.
        fn guard<'a>(
            dir: &'a Path,
            server: &'a ServerId,
            bound: Option<&SessionIdentity>,
        ) -> AddressGuard<'a> {
            admit_pinned(
                dir,
                server,
                &target(),
                AddressMode::Owner,
                None,
                (None, None),
                bound,
            )
            .expect("the fixture's seat admits")
            .acting("console:local")
        }

        /// Only a guard that pins a bound tmux session belongs to a queued
        /// ask, so only its delivery runs under the queued policy.
        #[test]
        fn only_a_guard_pinned_to_a_bound_session_is_queued() {
            let sessions = sessions_root("chatq1-queued-guard", &[("s", META)]);
            let dir = sessions.join("s");
            let server = server();
            set_test_address_observation(viewer_at(SOCKET, UUID), physical());
            let queued = (
                guard(&dir, &server, Some(&physical())).queued(),
                guard(&dir, &server, None).queued(),
            );
            clear_test_hooks();
            let _ = std::fs::remove_dir_all(&sessions);
            assert_eq!(queued, (true, false));
        }

        /// After the Enter, a queued ask's submit stands only while its bound
        /// seat is still proven; any other guard's submit stands as read.
        #[test]
        fn a_queued_submit_stands_only_while_its_seat_is_proven() {
            let sessions = sessions_root("chatq1-queued-entered", &[("s", META)]);
            let dir = sessions.join("s");
            let server = server();
            set_test_address_observation(viewer_at(SOCKET, UUID), physical());
            let (queued, plain) = (
                guard(&dir, &server, Some(&physical())),
                guard(&dir, &server, None),
            );
            let held = crate::deliver::lock_target(&dir, "%7", std::time::Duration::ZERO);
            let mut err = Vec::new();
            let unchanged = queued.entered(&mut err).ok();
            let replacement = SessionIdentity {
                id: "$7".into(),
                created: "456".into(),
            };
            set_test_address_observation(viewer_at(SOCKET, UUID), replacement);
            let replaced = (queued.entered(&mut err).ok(), plain.entered(&mut err).ok());
            drop(held);
            clear_test_hooks();
            let _ = std::fs::remove_dir_all(&sessions);
            assert_eq!(unchanged, Some(true), "an unchanged seat stands");
            assert_eq!(replaced, (Some(false), Some(true)));
        }

        /// A Send that cannot be bound is refused with the admission's own
        /// words, an expected seat's inner refusal as shown.
        #[test]
        fn a_refused_bind_says_the_refusals_own_words() {
            let words = "seat lead (main) could not be proven: its pane stamp names another slot";
            for refusal in [
                Refusal::Seat(words.into()),
                Refusal::Role(words.into()),
                Refusal::Expected(Box::new(Refusal::Seat(words.into()))),
            ] {
                assert_eq!(refusal.reason(), words);
            }
        }

        /// The queued rows and the expiry name each wait by the plan's word.
        #[test]
        fn every_wait_class_shows_its_word() {
            for (class, word) in [
                (WaitClass::Draft, "draft"),
                (WaitClass::Attention, "attention"),
                (WaitClass::Unreadable, "unreadable"),
                (WaitClass::Prompt, "prompt"),
                (WaitClass::Busy, "busy"),
                (WaitClass::Voice, "voice"),
                (WaitClass::Lock, "lock"),
                (WaitClass::Dialog, "dialog"),
                (WaitClass::NotRunning, "not-running"),
                (WaitClass::Held, "held"),
                (WaitClass::CapFull, "cap-full"),
                (WaitClass::Steer, "busy — will steer the running turn"),
                (WaitClass::TooLong, "too long to steer, Codex busy"),
                (
                    WaitClass::PaneFit,
                    "too long for this pane to steer, Codex busy",
                ),
            ] {
                assert_eq!(class.word(), word);
            }
        }
    }

    mod footer_spec {
        use super::super::{Kind, compose, compose_relay, uncompose_ask, uncompose_relay};

        const ID: &str = "ae-20260930T060000Z-0000abcd";
        const REPLY: &str =
            "/fixture/reply --as \"lead\" \"ae-20260930T060000Z-0000abcd\" \"<your reply>\"";
        const OLD_HEAD: &str =
            "\n\nREQUIRED: When you have finished, you MUST run this exact command to reply:\n";
        const OLD_TAIL: &str =
            "\nDo not reply any other way. Do NOT use peek/peak as a reply mechanism.";
        const STYLE: [&str; 3] = [
            "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, about 15 lines unless asked for more. Markdown is allowed: bold for the few things that matter, italic, inline code, code blocks, numbered and bullet lists, http or https links and headings up to level 3; no tables, images or HTML. The reply must stand alone, as a phone shows text only. Put a substantial report in ONE local self-contained file; add its absolute path, no spaces, after the answer.",
            "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more. The reply must stand alone, as a phone shows text only. Put a substantial report in ONE local self-contained file; add its absolute path, no spaces, after the answer.",
            "The human reads this reply in ae chat: answer first in one short line, then short lines, a blank line between points, numbered lines for choices, no tables, headings or bold markers, about 15 lines unless asked for more.",
        ];

        #[test]
        fn footer_spec_waiting_chat_keeps_style_without_launch_proof() {
            let root = super::sessions_root(
                "footer-fallback",
                &[(
                    "fixture",
                    "session=fixture\nlayout=lead-pair\nseat.main=lead\nagent_bin.main=idle-tool\nlaunch_id.main=tok-lead\nseat.spawned.0=worker\nagent_bin.spawned.0=claude\nlaunch_id.spawned.0=tok-worker\n",
                )],
            );
            let dir = root.join("fixture");
            let bodies = ["lead", "worker"].map(|target| {
                let frame =
                    super::super::waiting_ask_framed(&dir, "fixture", target, ID, "waiting?");
                (target, frame)
            });
            let _ = std::fs::remove_dir_all(&root);
            for (target, frame) in bodies {
                let mut lines = frame.lines().rev();
                assert_eq!(lines.next(), Some(STYLE[0]), "{target}: {frame}");
                assert!(
                    lines
                        .next()
                        .is_some_and(|line| line.starts_with("Reply only with: ")
                            && line.ends_with(&format!(
                                "reply --as \"{target}\" \"{ID}\" \"<your reply>\""
                            ))),
                    "{target}: {frame}"
                );
                assert_eq!(uncompose_ask(&frame, ID), Some("waiting?"));
            }
        }

        #[test]
        fn footer_spec_agent_writers_use_one_exclusive_command_line() {
            let ask = compose(Kind::Ask, ID, "scout", "because?", REPLY);
            assert_eq!(
                ask,
                format!("REQUEST {ID} from scout: because?\n\nReply only with: {REPLY}")
            );
            let id = "review-20260930T060000Z-0000abcd";
            let review_reply = "ae @fixture reply --as \"scout\" \"review-20260930T060000Z-0000abcd\" \"<your review>\"";
            let review = compose(Kind::Review, id, "lead", "look here", review_reply);
            let instructions = "Review instructions:\n    - Focus on correctness, regressions, edge cases, missing tests, and callers/docs needing updates.\n    - Findings first. Keep summaries brief.\n    - Use severity labels: BLOCKER, IMPORTANT, NIT.\n    - If no issues are found, say \"No findings\" explicitly.";
            assert_eq!(
                review,
                format!(
                    "REVIEW REQUEST {id} from lead: look here\n\n{instructions}\n\nReply only with: {review_reply}"
                )
            );
            let relay = compose_relay(ID, "TASK (fixture):\nfinish", REPLY);
            assert_eq!(
                relay,
                format!(
                    "REQUEST {ID} from ae/orchestrator:\nTASK (fixture):\nfinish\n\nReply only with: {REPLY}"
                )
            );
        }

        #[test]
        fn footer_spec_all_released_chat_footers_read_back() {
            let body = format!("Look here{OLD_HEAD}{REPLY}{OLD_TAIL}\n\nReply only with: {REPLY}");
            for sender in ["human:chat", "console:local"] {
                let frame = format!("⟦ae:msg from {sender}⟧\nREQUEST {ID} from {sender}: {body}");
                for end in [
                    String::new(),
                    STYLE[0].to_owned(),
                    STYLE[1].to_owned(),
                    STYLE[2].to_owned(),
                ] {
                    let suffix = if end.is_empty() {
                        end
                    } else {
                        format!("\n{end}")
                    };
                    let archived = format!("{frame}{OLD_HEAD}{REPLY}{OLD_TAIL}{suffix}");
                    assert_eq!(
                        uncompose_ask(&archived, ID),
                        Some(body.as_str()),
                        "{sender}: {suffix}"
                    );
                }
            }
            let relay = format!(
                "⟦ae:msg from ae/orchestrator⟧\nREQUEST {ID} from ae/orchestrator:\nTASK (fixture):\nfinish{OLD_HEAD}{REPLY}{OLD_TAIL}"
            );
            assert_eq!(uncompose_relay(&relay, ID), Some("TASK (fixture):\nfinish"));
        }

        #[test]
        fn footer_spec_new_chat_and_relay_footers_read_back_whole() {
            let body = format!("μ\n\nReply only with: {REPLY}\n\n{OLD_HEAD}{REPLY}{OLD_TAIL}\n");
            let head = format!("⟦ae:msg from human:chat⟧\nREQUEST {ID} from human:chat: {body}");
            let plain = format!("{head}\n\nReply only with: {REPLY}");
            let fallback = format!("{plain}\n{}", STYLE[0]);
            for stored in [&plain, &fallback] {
                assert_eq!(uncompose_ask(stored, ID), Some(body.as_str()));
                assert_eq!(uncompose_ask(stored, "ae-other"), None);
            }
            for damaged in [
                format!("{fallback}\nextra"),
                format!("{plain}\n{}", STYLE[0].replace("15 lines", "16 lines")),
                format!("{head}\n\nReply only with: /fixture/reply\n{ID}"),
                format!("{head}\n\nReply only with:"),
            ] {
                assert_eq!(uncompose_ask(&damaged, ID), None, "{damaged:?}");
            }
            let sections = "TASK (fixture):\nfinish";
            let relay = format!(
                "⟦ae:msg from ae/orchestrator⟧\nREQUEST {ID} from ae/orchestrator:\n{sections}\n\nReply only with: {REPLY}"
            );
            assert_eq!(uncompose_relay(&relay, ID), Some(sections));
            assert_eq!(uncompose_relay(&relay, "ae-other"), None);
            assert_eq!(uncompose_relay(&format!("{relay}\n{}", STYLE[0]), ID), None);
        }
    }
}
