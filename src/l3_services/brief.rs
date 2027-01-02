//! `ae brief` — one plain-text card per session: what it is for, what was
//! decided, who is stuck.
//!
//! The card answers the question `ae list` cannot: a listing names sessions and
//! their attention markers, and leaves the human to open each one to learn WHY.
//! A brief carries the reasons across — the goal, the latest checkpoint per memo
//! topic, each agent's declared state, and the leadership declarations that
//! explicitly ask the human to decide or unblock something.
//!
//! Two properties are deliberate:
//!
//! * **Explicit leadership sources only.** Nothing here infers that a human is
//!   needed. A `needs you:` line exists only when the session's main agent or
//!   its named `colead` DECLARED `waiting-user`/`blocked`. Open requests and
//!   worker declarations are intra-session traffic. There is no pane capture
//!   and no heuristic, so the section is either evidence or the words
//!   `none recorded`.
//! * **It writes nothing.** No tmux option, no event, no meta. The card is a
//!   read of the session store plus the world `ae list` already builds, which is
//!   why it is safe to run against somebody else's session.
//!
//! ## The two reads, and why they cannot contradict each other
//!
//! A card is built from TWO observations of one session: the world, read during
//! discovery, and the event container this module reads for the detail the world
//! does not carry. They are milliseconds apart and a session can move between
//! them, so the seam is closed rather than assumed away:
//!
//! * The STATE of an agent is always the world's — the same cell `ae list`
//!   prints. Only the age and the reason come from the second read, and only
//!   when the declaration found there still names that state. A newer
//!   declaration is DROPPED, not shown against the old cell.
//! * `attn:` is the world's operational rollup and `needs you:` is the human's
//!   leadership queue. They intentionally differ: worker trouble and open
//!   requests stay with the session's leaders.
//! * A session whose record could not be fully read is marked `degraded`, and
//!   its empty sections say `unknown` rather than claiming nothing was recorded.
//!
//! The module splits at the same seam the rest of the crate does: [`Card`] and
//! [`render`] are pure and carry every formatting decision, and [`card_for`] is
//! the one place that reads a session directory.
//!
//! ## `--full`
//!
//! [`full_card_for`] and [`render_full`] are the same card with nothing clipped.
//! They add the session's own uuid, label a memo or journal that could not be
//! read (the default card folds both into an empty section), and print one
//! DISPLAY-ONLY view token ([`view_token`]) for each seat whose latest
//! declaration is `waiting-user` or `blocked`. The default card is untouched:
//! its output is pinned byte for byte.

use std::fmt::Write as _;
use std::path::Path;

use crate::attention::Reason;
use crate::digest::{ObservedAttention, SessionEntry, Status};
use crate::events::SessionKey;
use crate::meta::Meta;
use crate::requests::{self, Status as RequestStatus};
use crate::state;
use crate::store::SourceRead;
use crate::time::Timestamp;

pub use crate::time::age;

/// What `ae brief` prints when its argv does not parse.
pub const USAGE: &str = "Usage: ae brief [session] [--all] [--since <duration>] [--full] [--seat <agent>]\n\n  \
                         session          the session to card; default is the caller's own,\n                   \
                         and --all when ae cannot name one\n  \
                         --all            every running session, most attention first\n  \
                         --since <dur>    drop topic records older than <dur> (90s, 30m, 2h, 3d)\n  \
                         --full           the same cards with nothing clipped, a uuid line and a view\n                   \
                         token for each seat waiting on you; read-only\n  \
                         --seat <agent>   print that ONE seat's seed pack instead of the cards:\n                   \
                         what a successor continuing it on another tool needs.\n                   \
                         Needs exactly one session, by name or the caller's own,\n                   \
                         and takes none of --all, --since or --full\n";

/// The width a card is written to fit — a terminal half, not a full one, so two
/// cards sit side by side in a split.
///
/// It bounds each FREE-TEXT line: goals, memo records and agent summaries are
/// clipped; human needs wrap. An identity is not — a name, a branch or a path
/// is what the reader has to type back, and a truncated one is worse than a
/// long line.
pub const WIDTH: usize = 100;

/// Continuation lines for a human need align with the card's section body.
const NEED_INDENT: usize = 4;

/// A valid 64-character owner leaves 11 characters on the first line. The
/// wrapper consumes at least half of each non-final line, so 13 lines carry at
/// least `5 + 11 * 48 + 96 = 629` characters: every persisted reason fits.
const MAX_NEED_LINES: usize = 13;

/// What a row says for a seat that declared no reason.
const NO_REASON: &str = "no reason given";

/// Which sessions a brief covers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Target {
    /// No session was named: the caller's own, and `--all` when ae cannot name
    /// one.
    #[default]
    Caller,
    /// `--all` — every running session.
    All,
    /// A named session, whatever its status.
    Named(String),
}

/// A parsed `ae brief` argv.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    /// Which sessions to card.
    pub target: Target,
    /// `--since`, in seconds — topic records older than this are dropped.
    pub since_secs: Option<i64>,
    /// `--seat` — the one seat to seed-pack instead of carding the session.
    pub seat: Option<String>,
    /// `--full` — the same cards with nothing clipped, plus the session uuid and a
    /// view token per waiting seat.
    pub full: bool,
}

/// The argv did not parse; the offending token, when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage(pub Option<String>);

impl Usage {
    /// The stderr text, offending token first when one was named.
    #[must_use]
    pub fn render(&self) -> String {
        match &self.0 {
            Some(token) => format!("ae brief: unexpected {token}\n{USAGE}"),
            None => USAGE.to_owned(),
        }
    }
}

/// Read `tail` — everything after the word `brief`.
///
/// ```
/// use ae::brief::{Args, Target, parse};
///
/// let words = |items: &[&str]| items.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
/// assert_eq!(parse(&[]), Ok(Args::default()));
/// assert_eq!(
///     parse(&words(&["--all", "--since", "2h"])),
///     Ok(Args { target: Target::All, since_secs: Some(7_200), seat: None, full: false })
/// );
/// assert_eq!(
///     parse(&words(&["aedev"])),
///     Ok(Args { target: Target::Named("aedev".to_owned()), since_secs: None, seat: None, full: false })
/// );
/// assert!(parse(&words(&["--frobnicate"])).is_err());
/// // A seed pack is one seat of one session, so the fleet and window flags are
/// // refused beside it, in either order.
/// assert!(parse(&words(&["--seat", "lead", "--all"])).is_err());
/// assert!(parse(&words(&["--all", "--seat", "lead"])).is_err());
/// assert!(parse(&words(&["--seat", "lead", "--since", "2h"])).is_err());
/// assert!(parse(&words(&["--since", "2h", "--seat", "lead"])).is_err());
///
/// // `--full` reads the same cards whole, so it stands beside the fleet, a name and `--since`,
/// // and a seed pack refuses it, in either order.
/// assert!(parse(&words(&["aedev", "--full", "--since", "2h"])).is_ok_and(|args| args.full));
/// assert!(parse(&words(&["--full", "--seat", "lead"])).is_err());
/// assert!(parse(&words(&["--seat", "lead", "--full"])).is_err());
/// ```
///
/// # Errors
///
/// [`Usage`] for an unknown flag, a second session name, `--since` without a
/// readable duration, `--all` alongside a name, or `--seat` beside `--all`,
/// `--since` or `--full`.
pub fn parse(tail: &[String]) -> Result<Args, Usage> {
    let mut args = Args::default();
    let mut index = 0;
    while let Some(token) = tail.get(index) {
        match token.as_str() {
            "--all" => {
                // A seed pack is ONE seat's, so the fleet flag contradicts it
                // whichever order the two arrive in.
                if matches!(args.target, Target::Named(_)) || args.seat.is_some() {
                    return Err(Usage(Some(token.clone())));
                }
                args.target = Target::All;
            }
            "--full" => {
                // A seed pack is not a card, so there is nothing for `--full` to uncut.
                if args.seat.is_some() {
                    return Err(Usage(Some(token.clone())));
                }
                args.full = true;
            }
            "--since" => {
                // `--since` DROPS old topic records, and the pack's parking note
                // is exactly the old record a successor cannot lose. The two are
                // refused together rather than silently reconciled.
                if args.seat.is_some() {
                    return Err(Usage(Some(token.clone())));
                }
                let value = tail.get(index + 1).ok_or(Usage(Some(token.clone())))?;
                args.since_secs = Some(duration_secs(value).ok_or(Usage(Some(value.clone())))?);
                index += 1;
            }
            "--seat" => {
                let value = tail.get(index + 1).ok_or(Usage(Some(token.clone())))?;
                if args.target == Target::All
                    || args.since_secs.is_some()
                    || args.full
                    || args.seat.is_some()
                {
                    return Err(Usage(Some(token.clone())));
                }
                args.seat = Some(value.clone());
                index += 1;
            }
            // A `-`/`--` token nothing above defines is a usage error, exactly
            // as a `list` tail treats one. A bare word is a session name.
            flag if flag.starts_with('-') => return Err(Usage(Some(token.clone()))),
            name => {
                if args.target != Target::Caller {
                    return Err(Usage(Some(token.clone())));
                }
                args.target = Target::Named(name.to_owned());
            }
        }
        index += 1;
    }
    Ok(args)
}

/// `90`, `45s`, `30m`, `2h`, `3d`, `1w` in seconds — a bare number is seconds.
fn duration_secs(text: &str) -> Option<i64> {
    let (digits, scale) = match text.as_bytes().last() {
        Some(b's') => (&text[..text.len() - 1], 1),
        Some(b'm') => (&text[..text.len() - 1], 60),
        Some(b'h') => (&text[..text.len() - 1], 3_600),
        Some(b'd') => (&text[..text.len() - 1], 86_400),
        Some(b'w') => (&text[..text.len() - 1], 604_800),
        _ => (text, 1),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i64>().ok()?.checked_mul(scale)
}

/// One memo topic's latest checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicLine {
    /// The topic the record was filed under.
    pub topic: String,
    /// How old the record is, in seconds; `None` when its timestamp is unreadable.
    pub age_secs: Option<i64>,
    /// Who wrote it.
    pub author: String,
    /// The record's text.
    pub text: String,
}

/// One agent's declared work state and observed attention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLine {
    /// The agent's name.
    pub name: String,
    /// The profile this agent launches through.
    pub profile: String,
    /// Its declared state, or `-` when it has declared none.
    pub state: String,
    /// How long ago it declared that.
    pub age_secs: Option<i64>,
    /// The reason it declared with the state, empty when it gave none.
    pub reason: String,
    /// The combined list attention class for this agent, when exact.
    pub attention: Option<Reason>,
    /// The standing observed condition from the same world read.
    pub observed_attention: Option<ObservedAttention>,
    /// The seat's suspected expired login stands, when exact.
    pub login: bool,
}

/// One seat that waits on the orchestrator role, off its CURRENT declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchestratorWait {
    /// The seat's name.
    pub owner: String,
    /// How long ago it declared the wait.
    pub age_secs: Option<i64>,
    /// The question it declared, whole.
    pub question: String,
}

/// The most reports the `reports to the orchestrator:` section shows.
pub const MAX_REPORTS: usize = 5;

/// A session's reports to the orchestrator of the last 24 hours, as a brief
/// shows them: the newest [`MAX_REPORTS`], newest first, and how many more the
/// window holds. Rows older than the window are neither shown nor counted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reports {
    /// The newest reports, newest first.
    pub shown: Vec<Report>,
    /// How many more reports the window holds.
    pub older: usize,
}

/// One report to the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The seat that reported.
    pub agent: String,
    /// The report's fresh id.
    pub id: String,
    /// How long ago it was recorded.
    pub age_secs: Option<i64>,
    /// The stored body file its row names, when it names one.
    pub body_file: Option<String>,
    /// Its whole text, once [`read_report_bodies`] read it.
    pub body: ReportBody,
}

/// What a brief knows of a report's whole text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportBody {
    /// Not read: a card the watchdog builds never reads a report's text.
    Unread,
    /// The whole text.
    Whole(String),
    /// Why the text could not be shown.
    Unavailable(String),
}

/// One human-needed seat or open-request fact used by brief and overview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// A roster seat that needs the human by its attention reason
    /// ([`Reason::needs_you`]), or a stale seat with a retained `blocked`
    /// reason or `waiting-user` question.
    Seat {
        /// The seat's name.
        owner: String,
        /// The seat's attention reason.
        reason: Reason,
        /// How long ago the observed or declared condition was recorded.
        age_secs: Option<i64>,
        /// The leading detail, with the retained declaration when present.
        detail: String,
    },
    /// A tracked `ask`/`review` nobody has answered.
    Unanswered {
        /// `ask` or `review`.
        kind: String,
        /// The request id (`ae-...`).
        reference: String,
        /// Who asked.
        from: String,
        /// Who was asked.
        to: String,
        /// How long it has waited.
        age_secs: i64,
        /// The question, as the opening event recorded it.
        question: String,
    },
}

impl Need {
    /// Whether this fact is a direct claim on the human's attention: every
    /// [`Need::Seat`], whatever its slot, and never an open request — request
    /// debt is counted on the header, not claimed.
    ///
    /// A fresh `waiting-agent` is never a [`Need`] at all (R3: quiet); an
    /// escalated one arrives here as `blocked` through the session's own
    /// classification, so this predicate stays the single gate on what claims
    /// the human.
    #[must_use]
    pub const fn claims_human(&self) -> bool {
        matches!(self, Self::Seat { .. })
    }

    /// The displayed seat reason, including `Stale` when a declaration
    /// claims the human.
    #[must_use]
    pub const fn human_reason(&self) -> Option<Reason> {
        match self {
            Self::Seat { reason, .. } => Some(*reason),
            Self::Unanswered { .. } => None,
        }
    }
}

/// One session's whole card, as data — every formatting decision lives in
/// [`render`], so a test can assert the facts without asserting the layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// The session's name.
    pub name: String,
    /// `running` / `unknown` / `stopped`.
    pub status: &'static str,
    /// The agent occupying the typed `main` roster slot, when established.
    pub main: Option<String>,
    /// The session-level attention rollup, when it is exact enough to show.
    pub attention: Option<Reason>,
    /// Open requests past the unanswered threshold that their target has not
    /// accepted — the digest's `unanswered`, `None` when the read was partial.
    pub unanswered: Option<usize>,
    /// The unread relay line from the fleet read, when there is one.
    pub unread_relays: Option<String>,
    /// The ae version the session was created under.
    pub ae_version: Option<String>,
    /// Snapshot time used for all three lifecycle ages.
    pub as_of: Timestamp,
    /// When the session was first created.
    pub created_epoch: Option<i64>,
    /// When the session was most recently launched or resumed.
    pub started_epoch: Option<i64>,
    /// When the session last did anything ae could see.
    pub active_epoch: Option<i64>,
    /// The live branch, when one is known.
    pub branch: Option<String>,
    /// Whether that work tree has tracked modifications — the watchdog's `*`.
    pub dirty: bool,
    /// The work dir, already shortened for display.
    pub work_dir: Option<String>,
    /// The session goal, in full.
    pub goal: Option<String>,
    /// The latest record per memo topic, newest first.
    pub topics: Vec<TopicLine>,
    /// One line per roster agent.
    pub agents: Vec<AgentLine>,
    /// Declared-state and open-request facts; [`Card::human_needs`] owns which
    /// ones are direct human claims.
    pub needs: Vec<Need>,
    /// The seats that wait on the orchestrator role. Never a [`Need`]: a fresh
    /// one claims no human, and one past its ceiling is a need by its reason.
    pub orchestrator_waits: Vec<OrchestratorWait>,
    /// The reports to the orchestrator of the last 24 hours. Never a [`Need`],
    /// and never in the fleet overview.
    pub reports: Reports,
    /// Whether the session's own record could not be fully read — the world's
    /// `degraded`. An empty section on a degraded card is `unknown`, never a
    /// claim that nothing was recorded.
    pub degraded: bool,
    /// Whether a memo file that EXISTS could not be read. Distinct from
    /// `degraded`: the memo is not part of the record the world reads, and a
    /// session can lose it while everything else is intact.
    pub memo_unreadable: bool,
    /// One line per running seat whose instructions are not shown current
    /// ([`crate::digest::StaleInstructions::brief_line`]), printed after the
    /// agents.
    pub instructions: Vec<String>,
    /// The seats, in roster order, whose instructions ae has not been able to
    /// prove current for so long that it says so ([`told`]).
    pub owed_instructions: Vec<OwedSeat>,
    /// One line per running seat whose undelivered brief still waits on a
    /// pane blocker its refusal named (a dialog, or a pane quote marked as
    /// pane text), printed after the instructions.
    pub pending_briefs: Vec<String>,
    /// The main seat's requested reseat, shown below its roster.
    pub requested_reseat: Option<String>,
}

impl Card {
    /// What an EMPTY section says.
    ///
    /// The distinction the whole card rests on: `none recorded` is a claim that
    /// the session recorded nothing, and only a complete read may make it. A
    /// degraded record supports no such claim, so it says `unknown` instead.
    #[must_use]
    pub const fn empty_section(&self) -> &'static str {
        if self.degraded {
            " unknown"
        } else {
            " none recorded"
        }
    }

    /// The highest displayed reason rank that needs the human, or `0` for
    /// none. A stale-led row with a retained declaration adds no rank.
    #[must_use]
    pub fn urgency(&self) -> i64 {
        Reason::needs_you_rollup(self.needs.iter().filter_map(Need::human_reason))
            .map_or(0, Reason::rank)
    }

    /// Direct human claims, including a declaration that still needs a human
    /// while the seat is stale.
    pub fn human_needs(&self) -> impl Iterator<Item = &Need> {
        self.needs.iter().filter(|need| need.claims_human())
    }

    /// Whether a seat has a suspected expired login or old instructions that ae
    /// measures: the overview tells it, and no change line of the pulse does.
    #[must_use]
    pub fn needs_repair(&self) -> bool {
        self.agents.iter().any(|agent| agent.login)
            || (self.owed_instructions.iter())
                .any(|seat| seat.class != crate::policy::Class::Unmeasured)
    }

    /// Pending intra-session asks and reviews, counted without exposing bodies.
    #[must_use]
    pub fn open_ask_count(&self) -> usize {
        self.needs
            .iter()
            .filter(|need| matches!(need, Need::Unanswered { .. }))
            .count()
    }
}

/// The most memo topics a card shows when no `--since` and no `--full` chose them.
pub const MAX_TOPICS: usize = 10;

/// The whole output for `cards`, in the order given, one blank line between,
/// each with its newest [`MAX_TOPICS`] topics.
#[must_use]
pub fn render(cards: &[Card]) -> String {
    render_topics(cards, MAX_TOPICS)
}

/// [`render`] with the newest `most` topics of each card.
#[must_use]
pub fn render_topics(cards: &[Card], most: usize) -> String {
    let mut out = String::new();
    for (index, card) in cards.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        push_card(&mut out, card, most);
    }
    out
}

/// What `ae brief` prints when nothing matched.
pub const NOTHING: &str = "ae brief: no session to brief\n";

/// Append one card.
fn push_card(out: &mut String, card: &Card, most: usize) {
    push_header(out, card, str::to_owned);
    out.push_str("  goal: ");
    out.push_str(&clip(
        card.goal.as_deref().filter(|goal| !goal.is_empty()),
        "none",
        WIDTH - 8,
    ));
    out.push('\n');

    out.push_str("  needs you:");
    if card.human_needs().next().is_none() {
        out.push_str(card.empty_section());
    }
    out.push('\n');
    for need in card.human_needs() {
        push_need(out, need);
        out.push('\n');
    }
    push_orchestrator_waits(out, &card.orchestrator_waits, |prefix, question| {
        wrapped(prefix, question, NO_REASON)
    });

    out.push_str("  topics:");
    if card.topics.is_empty() {
        out.push_str(if card.memo_unreadable {
            " unreadable"
        } else {
            card.empty_section()
        });
    }
    out.push('\n');
    for topic in card.topics.iter().take(most) {
        out.push_str("    ");
        push_padded(out, &topic.topic, 12);
        push_padded(out, &age(topic.age_secs), 6);
        push_padded(out, &topic.author, 14);
        out.push_str(&clip(Some(&topic.text), "", WIDTH - 36));
        out.push('\n');
    }
    let older = card.topics.len().saturating_sub(most);
    if older > 0 {
        let noun = if older == 1 { "topic" } else { "topics" };
        let name = &card.name;
        let _ = writeln!(out, "    and {older} older {noun}: ae brief {name} --full");
    }

    out.push_str("  agents:");
    if card.agents.is_empty() {
        out.push_str(card.empty_section());
    }
    out.push('\n');
    for agent in &card.agents {
        out.push_str("    ");
        push_padded(out, &agent.name, 14);
        push_padded(out, &agent.profile, 14);
        push_padded(out, &agent.state, 14);
        push_padded(out, &age(agent.age_secs), 6);
        if !agent.reason.is_empty() {
            out.push('"');
            out.push_str(&clip(Some(&agent.reason), "", WIDTH - 54));
            out.push('"');
        }
        // A line whose last column is empty must not carry the padding of one.
        trim_line_end(out);
        out.push('\n');
    }

    push_instructions(out, &card.instructions, str::to_owned);
    push_told(out, card);
    push_instructions(out, &card.pending_briefs, str::to_owned);
    if let Some(reseat) = &card.requested_reseat {
        out.push_str("  ");
        out.push_str(&clip(Some(reseat), "", WIDTH - 2));
        out.push('\n');
    }
    push_reports(out, &card.reports);
}

/// The `reports to the orchestrator:` section, left out when the window holds
/// no report: per report one row of seat, age and id, then its whole text
/// wrapped at the section body, and `and <n> older` for the rest of the window.
fn push_reports(out: &mut String, reports: &Reports) {
    if reports.shown.is_empty() {
        return;
    }
    out.push_str("  reports to the orchestrator:\n");
    let indent = " ".repeat(NEED_INDENT);
    for report in &reports.shown {
        let mut row = indent.clone();
        push_padded(&mut row, &clean_text(&report.agent), 14);
        push_padded(&mut row, &age(report.age_secs), 6);
        row.push_str(&clean_text(&report.id));
        out.push_str(&row);
        out.push('\n');
        let text = match &report.body {
            ReportBody::Whole(text) if !text.trim().is_empty() => text.clone(),
            ReportBody::Whole(_) => "(empty body)".to_owned(),
            ReportBody::Unread => "(body not read)".to_owned(),
            ReportBody::Unavailable(why) => format!("(body {why})"),
        };
        let width = WIDTH - NEED_INDENT;
        for line in wrap_text(&text, width, width, usize::MAX) {
            out.push_str(&indent);
            out.push_str(&line);
            out.push('\n');
        }
    }
    if reports.older > 0 {
        let _ = writeln!(out, "{indent}and {} older", reports.older);
    }
}

/// The `needs the orchestrator:` section, left out when no seat waits on the
/// role. `body` lays one cleaned question out behind its row's prefix.
fn push_orchestrator_waits(
    out: &mut String,
    waits: &[OrchestratorWait],
    body: fn(&str, &str) -> String,
) {
    if waits.is_empty() {
        return;
    }
    out.push_str("  needs the orchestrator:\n");
    for wait in waits {
        let mut prefix = " ".repeat(NEED_INDENT);
        push_padded(&mut prefix, &clean_text(&wait.owner), 14);
        push_padded(&mut prefix, &age(wait.age_secs), 6);
        out.push_str(&body(&prefix, &clean_text(&wait.question)));
        out.push('\n');
    }
}

/// One line per running seat whose instructions are not shown current, right
/// after the agents, each with the command that hands it the current ones.
fn push_instructions(out: &mut String, lines: &[String], tidy: fn(&str) -> String) {
    for line in lines {
        out.push_str(&tidy(line));
        out.push('\n');
    }
}

/// A seat with an old instruction debt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedSeat {
    pub name: String,
    pub class: crate::policy::Class,
    /// Its way back; the overview is due again when that changes.
    pub recover: Option<String>,
}

/// The most seats one clause of [`told`] names.
const MAX_NAMED: usize = 8;

/// The ONE line that tells a session's old debts, `owed` in roster order, or
/// `None` without one. Seats on a tool ae does not measure stand apart: a fresh
/// conversation does not prove them either.
#[must_use]
pub(crate) fn told(owed: &[OwedSeat]) -> Option<String> {
    let (unmeasured, unproved): (Vec<_>, Vec<_>) = owed
        .iter()
        .partition(|seat| seat.class == crate::policy::Class::Unmeasured);
    let clause = |seats: &[&OwedSeat], one: &str, many: &str| {
        let count = seats.len();
        let names: Vec<String> = seats
            .iter()
            .take(MAX_NAMED)
            .map(|seat| crate::evidence::inert(&seat.name))
            .collect();
        let rest = match count.saturating_sub(MAX_NAMED) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        (count > 0).then(|| {
            let what = if count == 1 { one } else { many };
            format!("{count} {what}: {}{rest}", names.join(", "))
        })
    };
    let clauses: Vec<String> = [
        clause(
            &unproved,
            "seat holds instructions that are not proved current",
            "seats hold instructions that are not proved current",
        ),
        clause(
            &unmeasured,
            "seat runs a tool whose instructions ae cannot measure",
            "seats run a tool whose instructions ae cannot measure",
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!clauses.is_empty()).then(|| clauses.join("; "))
}

/// The one line that tells the session's old instruction debts.
fn push_told(out: &mut String, card: &Card) {
    if let Some(line) = told(&card.owed_instructions) {
        out.push_str("  ");
        out.push_str(&line);
        out.push('\n');
    }
}

/// The line for one seat whose brief waits on a pane blocker: the seat, then
/// the refusal's clause, cleaned whole. A pane quote in the clause is already
/// marked as pane text and data.
fn pending_line(agent: &str, clause: &str) -> String {
    format!(
        "  {} brief pending: {}",
        clean_text(agent),
        clean_text(clause)
    )
}

/// `<name> · <status> · attn:<reason> · ae <ver> · <branch><dirty> · <path>` —
/// a segment ae does not know is left out rather than printed empty.
///
/// `tidy` is applied to every dynamic segment: the default card passes the
/// identity, `--full` passes [`clean_text`].
fn push_header(out: &mut String, card: &Card, tidy: fn(&str) -> String) {
    let mut segments: Vec<String> = vec![tidy(&card.name), card.status.to_owned()];
    if let Some(reason) = card.attention {
        segments.push(format!("attn:{}", reason.as_str()));
    }
    // Request debt: named, never claimed — the `needs you:` section below
    // holds only seats.
    if let Some(count) = card.unanswered.filter(|count| *count > 0) {
        segments.push(format!("unanswered:{count}"));
    }
    if let Some(line) = &card.unread_relays {
        segments.push(tidy(line));
    }
    if let Some(version) = card.ae_version.as_deref().filter(|v| !v.is_empty()) {
        segments.push(format!("ae {}", tidy(version)));
    }
    segments.push(crate::listing::lifecycle_ages(
        card.as_of,
        card.created_epoch,
        card.started_epoch,
        card.active_epoch,
    ));
    if let Some(branch) = card.branch.as_deref().filter(|b| !b.is_empty()) {
        segments.push(format!(
            "{}{}",
            tidy(branch),
            if card.dirty { "*" } else { "" }
        ));
    }
    if let Some(dir) = card.work_dir.as_deref().filter(|d| !d.is_empty()) {
        segments.push(tidy(dir));
    }
    // LAST, so it reads as a caveat on everything before it.
    if card.degraded {
        segments.push("degraded".to_owned());
    }
    out.push_str(&segments.join(" · "));
    out.push('\n');
}

/// The three padded columns of a `needs you:` entry, its free text and the words
/// that stand in for an empty one. `tidy` is applied to every dynamic field.
fn need_columns(need: &Need, tidy: fn(&str) -> String) -> (String, String, &'static str) {
    let mut prefix = " ".repeat(NEED_INDENT);
    let (detail, fallback) = match need {
        Need::Seat {
            owner,
            reason,
            age_secs,
            detail,
        } => {
            push_padded(&mut prefix, &tidy(owner), 14);
            push_padded(&mut prefix, reason.as_str(), 14);
            push_padded(&mut prefix, &age(*age_secs), 6);
            (detail.as_str(), NO_REASON)
        }
        Need::Unanswered {
            kind,
            reference: _,
            from,
            to,
            age_secs,
            question,
        } => {
            // The SAME three columns a declared need uses, so the section reads
            // as one grid rather than as two tables that happen to be adjacent.
            push_padded(&mut prefix, &tidy(kind), 14);
            push_padded(&mut prefix, &format!("{} → {}", tidy(from), tidy(to)), 14);
            push_padded(&mut prefix, &age(Some(*age_secs)), 6);
            (question.as_str(), "no text recorded")
        }
    };
    (prefix, tidy(detail), fallback)
}

/// One `needs you:` entry.
fn push_need(out: &mut String, need: &Need) {
    let (prefix, detail, fallback) = need_columns(need, str::to_owned);
    out.push_str(&wrapped(&prefix, &detail, fallback));
}

/// `detail`, or `fallback` for an empty one, wrapped behind `prefix`, each
/// continuation line at the card's section body.
fn wrapped(prefix: &str, detail: &str, fallback: &str) -> String {
    let detail = if detail.is_empty() { fallback } else { detail };
    let first_width = WIDTH.saturating_sub(prefix.chars().count()).max(1);
    let mut lines = wrap_text(detail, first_width, WIDTH - NEED_INDENT, MAX_NEED_LINES);
    if lines.is_empty() {
        lines.push(fallback.to_owned());
    }
    let join = format!("\n{}", " ".repeat(NEED_INDENT));
    format!("{prefix}{}", lines.join(&join))
}

/// Clean and word-wrap free text. A non-final line consumes at least half its
/// width; when no such whitespace boundary exists it consumes the whole width.
/// Only text beyond `max_lines` is replaced by an ellipsis.
pub(crate) fn wrap_text(
    text: &str,
    first_width: usize,
    continuation_width: usize,
    max_lines: usize,
) -> Vec<String> {
    let clean = clean_text(text);
    let mut lines = Vec::new();
    let mut rest = clean.as_str();
    let mut width = first_width.max(1);
    while !rest.is_empty() && lines.len() < max_lines {
        let take = rest.chars().count().min(width);
        let boundary = (rest.chars().count() > width)
            .then(|| {
                rest.char_indices()
                    .take(take + 1)
                    .filter(|(_, ch)| ch.is_whitespace())
                    .map(|(index, _)| index)
                    .filter(|index| rest[..*index].chars().count() <= width)
                    .filter(|index| rest[..*index].chars().count() >= width / 2)
                    .fold(None, |_, index| Some(index))
            })
            .flatten();
        let end = boundary.unwrap_or_else(|| {
            rest.char_indices()
                .nth(take)
                .map_or(rest.len(), |(index, _)| index)
        });
        let mut line = rest[..end].trim_end().to_owned();
        rest = rest[end..].trim_start();
        if !rest.is_empty() && lines.len() + 1 == max_lines {
            line = line.chars().take(width.saturating_sub(1)).collect();
            line.push('…');
            rest = "";
        }
        lines.push(line);
        width = continuation_width.max(1);
    }
    lines
}

pub(crate) fn clean_text(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut in_run = false;
    for ch in text.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !in_run {
                clean.push(' ');
                in_run = true;
            }
        } else {
            clean.push(ch);
            in_run = false;
        }
    }
    clean.trim().to_owned()
}

/// `field` then spaces to `width`, and at least one space when it overruns.
fn push_padded(out: &mut String, field: &str, width: usize) {
    out.push_str(field);
    let printed = field.chars().count();
    for _ in printed..width {
        out.push(' ');
    }
    if printed >= width {
        out.push(' ');
    }
}

/// Drop the trailing spaces of the line being built.
fn trim_line_end(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
}

/// `text` capped at `max` characters, the last reserved for an ellipsis, or
/// `fallback` when there is nothing to show.
fn clip(text: Option<&str>, fallback: &str, max: usize) -> String {
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return fallback.to_owned();
    };
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(max.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

// ── collection: the one place a session directory is read ───────────────────

/// Build `entry`'s card from the session store at `dir`.
///
/// The CLI fills the scoped relay line from `World::relay_line_for` after
/// building the card. The card's session read cannot establish that scope.
///
/// `home` shortens the work dir to a `~` path when it is under it. `dirty` is
/// the work-tree fact the caller observed, passed in so a card can be built
/// without asking git anything.
///
/// **Everything but the memo file comes off ONE read of the event container**,
/// through the same two sensors the helpers use — [`crate::state::latest`] for a
/// declaration and the session-aware request sensor for an open request. A
/// brief does not open a session's meta or its event log a second time: the
/// world it is handed was already built from that read, and a second reader is
/// a second chance to disagree with it.
///
/// It holds no report to the orchestrator: the watchdog's cards never need
/// one. The CLI asks for reports and a memo warning in the same read.
#[must_use]
pub fn card_for(
    entry: &SessionEntry,
    dir: &Path,
    home: Option<&Path>,
    dirty: bool,
    now: Timestamp,
    since_secs: Option<i64>,
) -> Card {
    card_from(entry, dir, home, dirty, now, since_secs, false).0
}

/// The card of [`card_for`], with the reports only when `with_reports`.
pub(crate) fn card_from(
    entry: &SessionEntry,
    dir: &Path,
    home: Option<&Path>,
    dirty: bool,
    now: Timestamp,
    since_secs: Option<i64>,
    with_reports: bool,
) -> (Card, Option<String>) {
    let store = crate::store::open(dir);
    let container = store.complete_records();
    let agents = agent_lines(entry, &container, now);
    // LOUD, deliberately: `memo_bytes_or_empty` is the compaction handover's
    // quiet read, and rendering an unreadable memory as an empty one is the
    // one thing `store.rs` says a human read must not do.
    let memo = store.memo_bytes();
    let session_id = crate::meta::session_id_in(dir);
    let session = SessionKey::new(&entry.name, &session_id);
    let mut needs = needs(&agents, &container, session, now);
    if entry.status != Status::Running {
        needs.extend(dialog_needs(&container, session, now));
    }
    let card = build_card(
        entry,
        home,
        dirty,
        now,
        since_secs,
        Sources {
            agents,
            needs,
            memo: memo.as_deref().unwrap_or_default(),
            memo_unreadable: memo.is_err(),
            reports: if with_reports {
                reports(
                    &crate::events::EventLog::parse_bytes(
                        &container,
                        crate::events::Cursor::default(),
                    )
                    .events,
                    now,
                )
            } else {
                Reports::default()
            },
        },
    );
    (
        card,
        crate::damage::memo(memo.as_deref().unwrap_or_default()).warning(&store.memo_path(), false),
    )
}

/// What one card is built from: the agent lines, the needs and the memo bytes,
/// so the default path and `--full` derive them differently and build the card
/// identically.
struct Sources<'a> {
    /// One line per roster agent.
    agents: Vec<AgentLine>,
    /// Declared-state and open-request facts.
    needs: Vec<Need>,
    /// The memo container's bytes.
    memo: &'a [u8],
    /// Whether a memo file that EXISTS could not be read.
    memo_unreadable: bool,
    /// The reports to the orchestrator, bodies unread.
    reports: Reports,
}

/// The card for `entry` out of `sources`: every field of [`Card`], whichever
/// reader produced them.
fn build_card(
    entry: &SessionEntry,
    home: Option<&Path>,
    dirty: bool,
    now: Timestamp,
    since_secs: Option<i64>,
    sources: Sources<'_>,
) -> Card {
    Card {
        name: entry.name.clone(),
        status: entry.status.as_str(),
        main: entry.main_agent.clone(),
        // The same exactness rule the table applies: a class marker is not
        // printed off partial evidence.
        attention: entry.attention.filter(|_| entry.attention_is_exact()),
        unanswered: entry.unanswered,
        unread_relays: None,
        ae_version: entry.ae_version.clone(),
        as_of: now,
        created_epoch: entry.created_epoch,
        started_epoch: entry.started_epoch,
        active_epoch: entry.last_active_epoch,
        branch: entry.branch.clone(),
        dirty,
        work_dir: entry.work_dir.as_deref().map(|path| short_path(path, home)),
        goal: entry.goal.clone(),
        topics: topic_lines(sources.memo, now, since_secs),
        memo_unreadable: sources.memo_unreadable,
        needs: sources.needs,
        orchestrator_waits: orchestrator_waits(entry, now),
        reports: sources.reports,
        agents: sources.agents,
        degraded: entry.degraded,
        instructions: entry
            .instructions
            .iter()
            .map(|(agent, fact)| fact.brief_line(agent))
            .collect(),
        owed_instructions: entry
            .instructions
            .iter()
            .filter_map(|(agent, fact)| {
                let (class, recover) = fact.told()?;
                Some(OwedSeat {
                    name: agent.clone(),
                    class,
                    recover: recover.map(str::to_owned),
                })
            })
            .collect(),
        pending_briefs: entry
            .pending_briefs
            .iter()
            .map(|(agent, clause)| pending_line(agent, clause))
            .collect(),
        requested_reseat: entry
            .requested_reseat
            .as_ref()
            .map(|reseat| reseat.brief.clone()),
    }
}

/// The work dir as a card shows it: `~`-relative under `home`, else verbatim.
pub(crate) fn short_path(path: &str, home: Option<&Path>) -> String {
    let Some(home) = home.map(|home| home.to_string_lossy().into_owned()) else {
        return path.to_owned();
    };
    if home.is_empty() {
        return path.to_owned();
    }
    match path.strip_prefix(&home) {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

/// The latest record per topic in a `memo.tsv`, newest first.
///
/// The file is read by [`crate::memo::records`] — the ONE parser of this
/// hand-editable container, shared with [`crate::memo::render`], so a brief and
/// a `memo read` can never disagree about what a record is. Totality over
/// hostile bytes is that parser's property and is proven there.
///
/// What is added here is total too: [`String::from_utf8_lossy`], a
/// [`Timestamp::parse`] that returns `None`, and a saturating subtraction — no
/// index, no slice range, no `unwrap`.
///
/// ```
/// use ae::brief::topic_lines;
/// use ae::time::Timestamp;
///
/// let now = Timestamp::parse("2026-09-06T12:00:00Z").unwrap();
/// let file = concat!(
///     "2026-09-06T11:00:00Z\tcl:lead\tdecision\troute review through ae\n",
///     "2026-09-06T11:30:00Z\tcl:lead\tdecision\tand gate once per merge\n",
///     "2026-09-06T11:50:00Z\tcl:brief\tparking\tresume here: renderer half done\n",
/// );
/// let lines = topic_lines(file.as_bytes(), now, None);
/// // One line per topic, newest topic first, each carrying that topic's LATEST record.
/// assert_eq!(
///     lines.iter().map(|line| line.topic.as_str()).collect::<Vec<_>>(),
///     ["parking", "decision"]
/// );
/// assert_eq!(lines[1].text, "and gate once per merge");
/// assert_eq!(lines[1].age_secs, Some(1_800));
/// ```
#[must_use]
pub fn topic_lines(container: &[u8], now: Timestamp, since_secs: Option<i64>) -> Vec<TopicLine> {
    aged(&filed(container), now, since_secs)
}

/// One memo topic's latest record as filed: its timestamp kept rather than
/// aged, so the age can be judged later than the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filed {
    /// The topic the record was filed under.
    pub topic: String,
    /// When it was filed; `None` when its timestamp is unreadable.
    pub stamp: Option<Timestamp>,
    /// Who wrote it.
    pub author: String,
    /// The record's text.
    pub text: String,
}

/// The latest record per topic in `container`, each topic where it was first
/// filed: the half of [`topic_lines`] that reads the bytes.
#[must_use]
pub fn filed(container: &[u8]) -> Vec<Filed> {
    let mut latest: Vec<Filed> = Vec::new();
    for record in crate::memo::records(container) {
        let line = Filed {
            topic: String::from_utf8_lossy(record.topic).into_owned(),
            stamp: Timestamp::parse(&String::from_utf8_lossy(record.ts)),
            author: String::from_utf8_lossy(record.author).into_owned(),
            text: String::from_utf8_lossy(record.text).into_owned(),
        };
        // Append-only, so a later record for a topic REPLACES the one held.
        match latest.iter().position(|held| held.topic == line.topic) {
            Some(at) => latest[at] = line,
            None => latest.push(line),
        }
    }
    latest
}

/// [`filed`] judged at `now`: the half of [`topic_lines`] that ages, keeps
/// and orders.
#[must_use]
pub fn aged(filed: &[Filed], now: Timestamp, since_secs: Option<i64>) -> Vec<TopicLine> {
    let mut latest: Vec<TopicLine> = filed
        .iter()
        .map(|filed| TopicLine {
            topic: filed.topic.clone(),
            age_secs: filed.stamp.map(|stamp| stamp.seconds_until(now)),
            author: filed.author.clone(),
            text: filed.text.clone(),
        })
        .collect();
    // `--since` drops what is older; a record whose timestamp did not parse has
    // no age to judge, so it is kept rather than silently dropped.
    if let Some(window) = since_secs {
        latest.retain(|line| line.age_secs.is_none_or(|age| age <= window));
    }
    // Newest first: an unreadable timestamp sorts last rather than first.
    latest.sort_by_key(|line| line.age_secs.unwrap_or(i64::MAX));
    latest
}

/// One line per agent, in roster order.
///
/// The STATE is the world's — the same cell `ae list` prints, under the same
/// exactness rule. Only the age and the reason are read here, and only for a
/// declaration that still agrees with that cell: a `Latest` naming some other
/// value describes a superseded declaration, and its reason would be a caption
/// on the wrong state.
pub(crate) fn agent_lines(
    entry: &SessionEntry,
    container: &[u8],
    now: Timestamp,
) -> Vec<AgentLine> {
    entry
        .agents
        .iter()
        .map(|agent| {
            let state = match (entry.agent_state_is_exact(), agent.state.as_deref()) {
                (true, Some(state)) => state.to_owned(),
                (true, None) => "-".to_owned(),
                (false, _) => "unknown".to_owned(),
            };
            let declared = state::latest(container, &agent.reference)
                .filter(|latest| latest.value == state.as_bytes());
            AgentLine {
                name: agent.name.clone(),
                profile: agent.alias.clone(),
                state,
                age_secs: declared.as_ref().and_then(|latest| {
                    Timestamp::parse(&String::from_utf8_lossy(&latest.ts))
                        .map(|ts| ts.seconds_until(now))
                }),
                reason: declared
                    .map(|latest| String::from_utf8_lossy(&latest.reason).into_owned())
                    .unwrap_or_default(),
                attention: entry.attention_is_exact().then_some(agent.reason).flatten(),
                observed_attention: agent.observed_attention.clone(),
                login: entry.attention_is_exact() && agent.login,
            }
        })
        .collect()
}

/// Collect the human-needed seats and the open requests once. Every roster
/// seat whose attention or retained declaration claims the human. The overview
/// also uses the count of open requests.
fn needs(
    agents: &[AgentLine],
    container: &[u8],
    session: SessionKey<'_>,
    now: Timestamp,
) -> Vec<Need> {
    let mut needs = seat_needs(agents, now);
    for request in requests::states_in(container, session) {
        if request.status != RequestStatus::Pending {
            continue;
        }
        let text = |field: &[u8]| String::from_utf8_lossy(field).into_owned();
        needs.push(Need::Unanswered {
            kind: text(&request.kind),
            reference: text(&request.id),
            from: text(&request.from),
            to: text(&request.to),
            age_secs: Timestamp::parse(&text(&request.at))
                .map_or(0, |sent| sent.seconds_until(now)),
            question: text(&request.summary),
        });
    }
    needs
}

/// Stopped cards retain the last open question. Running seats already
/// carry it in their observed attention.
fn dialog_needs(container: &[u8], session: SessionKey<'_>, now: Timestamp) -> Vec<Need> {
    let events: Vec<crate::events::Event> = crate::event_text::read_lines(container)
        .into_iter()
        .filter_map(|line| crate::events::Event::parse_line(&String::from_utf8_lossy(line)).ok())
        .collect();
    crate::dialog::open_episodes(&events, session)
        .into_iter()
        .map(|(_, episode)| Need::Seat {
            detail: crate::session::dialog_words(&episode.pane),
            age_secs: events
                .get(episode.at)
                .map(|opened| opened.ts.seconds_until(now)),
            owner: episode.agent,
            reason: Reason::Blocked,
        })
        .collect()
}

/// The seats among `agents` that claim the human. A stale record alone claims
/// nobody, but it can lead the need from an explicit human question or block.
fn seat_needs(agents: &[AgentLine], now: Timestamp) -> Vec<Need> {
    agents
        .iter()
        .filter_map(|agent| {
            // A damaged row can hide the combined reason. The session reader
            // still proves an open dialog from the valid rows for this seat.
            let reason = agent.attention.or_else(|| {
                let observed = agent.observed_attention.as_ref()?;
                (observed.record.as_ref()?.action == crate::dialog::OPEN_ACTION)
                    .then_some(observed.reason)
            })?;
            // The observed record leads when it raised the seat's reason, and
            // a standing seat-level unreachable row (F9) leads before a
            // higher-ranked declaration, which then follows its words.
            let observed = agent.observed_attention.as_ref().filter(|observed| {
                observed.reason == reason
                    || observed
                        .record
                        .as_ref()
                        .is_some_and(|record| record.seat_unreachable)
            });
            // These declarations keep their words when a record leads. An
            // escalated waiting-agent can yield to the observed reason alone.
            let keep_declaration = matches!(agent.state.as_str(), "waiting-user" | "blocked");
            let reason = if observed
                .and_then(|reading| reading.record.as_ref())
                .is_some_and(|record| record.unreachable_lead)
            {
                Reason::Blocked
            } else {
                reason
            };
            if !(reason.needs_you() || keep_declaration && observed.is_some()) {
                return None;
            }
            let (age_secs, detail) = if let Some(observed) = observed {
                let record = observed.record.as_ref();
                let detail = match record {
                    Some(record) => record.summary.as_str(),
                    None if reason == Reason::Dead => "pane is absent",
                    None => "",
                };
                (
                    record.map(|record| record.at.seconds_until(now)),
                    if keep_declaration {
                        detail_with_declaration(detail, &agent.state, &agent.reason)
                    } else {
                        detail.to_owned()
                    },
                )
            } else {
                (agent.age_secs, agent.reason.clone())
            };
            Some(Need::Seat {
                owner: agent.name.clone(),
                reason,
                age_secs,
                detail,
            })
        })
        .collect()
}

fn detail_with_declaration(detail: &str, state: &str, declared: &str) -> String {
    let declared = clean_text(declared);
    if declared.is_empty() {
        return detail.to_owned();
    }
    let detail = clean_text(detail);
    let marker = if detail.is_empty() {
        format!("{state}: ")
    } else {
        format!(" · {state}: ")
    };
    // Both need renderers can wrap REASON_MAX characters. Keep up to a line
    // of the declaration available when the observation fills that budget.
    let room = state::REASON_MAX - marker.chars().count();
    let detail = clip(Some(&detail), "", room - declared.chars().count().min(96));
    let declared = clip(Some(&declared), "", room - detail.chars().count());
    format!("{detail}{marker}{declared}")
}

/// One line per agent, in roster order, from the WORLD alone.
///
/// The state is the world's, as in [`agent_lines`]; the reason and the age are
/// the words of the seat's typed [`crate::digest::Declaration`], the event the
/// state cell itself reads, so no later read of the journal can lend a seat a
/// reason or a newer state the world never saw. Only a seat whose state is
/// exact carries them.
pub(crate) fn agent_lines_from_world(entry: &SessionEntry, now: Timestamp) -> Vec<AgentLine> {
    let exact = entry.agent_state_is_exact();
    entry
        .agents
        .iter()
        .map(|agent| {
            let state = match (exact, agent.state.as_deref()) {
                (true, Some(state)) => state.to_owned(),
                (true, None) => "-".to_owned(),
                (false, _) => "unknown".to_owned(),
            };
            let declared = match (&agent.declaration, exact) {
                (Some(crate::digest::Declaration::Made { reason, at, .. }), true) => {
                    Some((reason, *at))
                }
                _ => None,
            };
            AgentLine {
                name: agent.name.clone(),
                profile: agent.alias.clone(),
                state,
                age_secs: declared
                    .and_then(|(_, at)| at)
                    .map(|at| Timestamp::from_epoch(at).seconds_until(now)),
                reason: declared
                    .map(|(reason, _)| reason.clone())
                    .unwrap_or_default(),
                attention: entry.attention_is_exact().then_some(agent.reason).flatten(),
                observed_attention: agent.observed_attention.clone(),
                login: entry.attention_is_exact() && agent.login,
            }
        })
        .collect()
}

/// The seats of `entry` whose CURRENT declaration waits on the orchestrator
/// role. The world types a wait target only while the wait is current, so a
/// superseded one is never read here, and an inexact state names no seat.
fn orchestrator_waits(entry: &SessionEntry, now: Timestamp) -> Vec<OrchestratorWait> {
    if !entry.agent_state_is_exact() {
        return Vec::new();
    }
    entry
        .agents
        .iter()
        .filter_map(|agent| match &agent.declaration {
            Some(crate::digest::Declaration::Made {
                reason,
                at,
                on: Some(on),
                ..
            }) if on.is_orchestrator() => Some(OrchestratorWait {
                owner: agent.name.clone(),
                age_secs: at.map(|at| Timestamp::from_epoch(at).seconds_until(now)),
                question: reason.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// The reports to the orchestrator among `events`, as of `now`
/// ([`crate::tracked::report_rows`], the predicate the change pulse reads
/// too), their text unread.
fn reports(events: &[crate::events::Event], now: Timestamp) -> Reports {
    let rows = crate::tracked::report_rows(events);
    let window = crate::tracked::reports_in_window(&rows, now);
    let older = window.len().saturating_sub(MAX_REPORTS);
    let shown = window
        .into_iter()
        .take(MAX_REPORTS)
        .map(|row| Report {
            agent: row.agent.to_owned(),
            id: row.id.to_owned(),
            age_secs: Some(row.ts.seconds_until(now)),
            body_file: row.body_file.map(str::to_owned),
            body: ReportBody::Unread,
        })
        .collect();
    Reports { shown, older }
}

/// Read the whole text of each report `card` shows from the session at
/// `dir`: only a file in its `messages/` whose name is the one
/// [`crate::deliver::store_body`] gives that report, at most
/// [`crate::send::REPORT_BODY_CAP`] bytes. A text that cannot be shown says
/// why; the report itself stays. Only `ae brief` calls this: the watchdog's
/// cards never read a report's text.
pub fn read_report_bodies(card: &mut Card, dir: &Path) {
    for report in &mut card.reports.shown {
        report.body = report_body(dir, report);
    }
}

/// One report's text, or why it cannot be shown.
fn report_body(dir: &Path, report: &Report) -> ReportBody {
    use crate::store::Oversized;
    let unavailable = |why: &str| ReportBody::Unavailable(why.to_owned());
    let Some(recorded) = report.body_file.as_deref().map(Path::new) else {
        return unavailable("not recorded");
    };
    let in_messages = recorded.parent().and_then(Path::file_name) == Some("messages".as_ref());
    let name = recorded
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| in_messages && is_report_body_name(&report.id, name));
    let Some(name) = name else {
        return unavailable("refused: not this report's body in this session's messages");
    };
    let cap = crate::send::REPORT_BODY_CAP;
    match crate::store::read_capped_in(&dir.join("messages"), name, cap as u64) {
        Ok(SourceRead::Ready(bytes)) => {
            String::from_utf8(bytes).map_or_else(|_| unavailable("is not UTF-8"), ReportBody::Whole)
        }
        Ok(SourceRead::Absent) => unavailable("missing"),
        Ok(SourceRead::Invalid(what)) => ReportBody::Unavailable(format!("refused: {what}")),
        Ok(SourceRead::Unreadable(why)) => ReportBody::Unavailable(format!("unreadable: {why}")),
        Err(Oversized) => ReportBody::Unavailable(format!("over {cap} bytes")),
    }
}

/// Whether `name` is the body file name of report `id`:
/// `<id>.send.<6 lowercase hex>.txt`.
fn is_report_body_name(id: &str, name: &str) -> bool {
    name.strip_prefix(id)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_prefix(crate::tracked::REPORT_ACTION))
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".txt"))
        .is_some_and(|hex| {
            hex.len() == 6 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The cards for `entries`, most actionable first, ties broken by name.
///
/// Sorting lives here rather than at the call site because "most attention
/// first" is what `--all` MEANS, and a second ordering path is a second chance
/// to disagree with it.
#[must_use]
pub fn ordered(mut cards: Vec<Card>) -> Vec<Card> {
    cards.sort_by(by_urgency);
    cards
}

/// Most actionable first, ties broken by name: the one order of `--all`.
fn by_urgency(left: &Card, right: &Card) -> std::cmp::Ordering {
    right
        .urgency()
        .cmp(&left.urgency())
        .then_with(|| left.name.as_bytes().cmp(right.name.as_bytes()))
}

/// Whether this entry's work tree is worth asking git about — a stopped or
/// degraded session has nothing live to be dirty.
#[must_use]
pub fn wants_git(entry: &SessionEntry) -> bool {
    entry.status != Status::Stopped
        && !entry.degraded
        && entry.work_dir.as_deref().is_some_and(|dir| !dir.is_empty())
}

// ── `--full`: the card with nothing clipped ─────────────────────────────────

/// What the word `unknown` stands for in the uuid line: no usable `session_id`.
const UNKNOWN: &str = "unknown";

/// Why the session's detail could not be joined to the card, in the words both
/// the `topics:` line and a view row use.
const CHANGED: &str = "session record changed since it was read";

/// One session's card as `--full` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullCard {
    /// The card: the world's agents and needs, the memo's topics.
    pub card: Card,
    /// The session's own uuid, lower-case, or `unknown` when the meta names no
    /// usable one (no row, a malformed row, or two rows). It is the uuid of the
    /// SAME read of the session that supplied the header, the goal and the
    /// roster ([`SessionEntry::session_uuid`]), never a second read by path.
    pub uuid: String,
    /// What the `topics:` line says instead of records when the memo cannot be
    /// shown: `unreadable (<why>)` for a memo that exists and cannot be read,
    /// `unavailable (...)` for one that may belong to a replaced session. `None`
    /// for a readable or an absent file; an absent file reads nothing at all.
    pub topics_note: Option<String>,
    /// The waiting seats' declarations.
    pub declarations: Declarations,
}

/// The declarations section of a [`FullCard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declarations {
    /// The event journal exists and could not be read: why. Never an empty list.
    Unreadable(String),
    /// The world read the journal only in part, so it could not establish the
    /// seats' states and no declaration is named. Never an empty list.
    Partial,
    /// One row per seat whose declared state is `waiting-user` or `blocked`, in
    /// roster order; empty when no seat is waiting.
    Seats(Vec<Declaration>),
}

/// One waiting seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// The seat's name.
    pub owner: String,
    /// Its latest declared state: `waiting-user` or `blocked`.
    pub state: String,
    /// The [`view_token`] of that declaration, or why ae could not form one.
    pub view: Result<String, String>,
}

/// The two declared states that claim the human.
const WAITING_STATES: [&str; 2] = ["waiting-user", "blocked"];

/// Build `entry`'s card for `--full` from the world's entry and the session
/// store at `dir`.
///
/// **Everything about the seats comes from the WORLD**, the read that built
/// `entry`: the agent states, the reasons and ages (the typed
/// [`crate::digest::Declaration`] of the event the state cell reads), the
/// seat needs, the declarations and the view tokens' reason, time and digest.
/// A later read of the journal can therefore neither lend a seat a reason nor supply a
/// newer state the header never saw, and a record the world distrusted is never
/// presented as a readable one.
///
/// What the world does not carry is read from `dir`: the memo, the open dialog
/// episodes, the journal's readability for the `unreadable (<why>)` label, and
/// the roster slots and launch ids a view token names. The card includes them only while
/// the meta at `dir` still names the session the world read, checked before the
/// reads and again after them. On a mismatch the memo and the journal label are
/// withheld and every view reads `unavailable (session record changed since it
/// was read)`.
#[must_use]
pub fn full_card_for(
    entry: &SessionEntry,
    dir: &Path,
    home: Option<&Path>,
    dirty: bool,
    now: Timestamp,
    since_secs: Option<i64>,
) -> FullCard {
    diagnosed_full(entry, dir, home, dirty, now, since_secs).0
}

pub(crate) fn diagnosed_full(
    entry: &SessionEntry,
    dir: &Path,
    home: Option<&Path>,
    dirty: bool,
    now: Timestamp,
    since_secs: Option<i64>,
) -> (FullCard, Option<String>) {
    let store = crate::store::open(dir);
    let world_uuid = entry.session_uuid.as_deref();
    let meta_bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let meta = std::str::from_utf8(&meta_bytes).ok().map(Meta::parse);
    let mut joined = meta.as_ref().and_then(Meta::session_id) == world_uuid;
    let mut journal_why = None;
    let mut memo = Vec::new();
    let mut topics_note = None;
    let mut journal = Vec::new();
    if joined {
        // One classified read gives both the verdict and the rows: the
        // parser leaves an incomplete tail out itself.
        (journal, journal_why) = whole(store.events_source());
        let (bytes, why) = whole(store.memo_source());
        memo = bytes;
        topics_note = why.map(|why| format!("unreadable ({why})"));
        // The record may have been replaced while the memo was read: look again.
        let again = crate::meta::session_id_in(dir);
        joined = Some(again.as_str()).filter(|id| !id.is_empty()) == world_uuid;
    }
    if !joined {
        journal_why = None;
        journal = Vec::new();
        memo = Vec::new();
        topics_note = Some(format!("unavailable ({CHANGED})"));
    }
    let agents = agent_lines_from_world(entry, now);
    let mut needs = seat_needs(&agents, now);
    if entry.status != Status::Running
        && let Some(uuid) = world_uuid
    {
        let session = SessionKey::new(&entry.name, uuid);
        needs.extend(dialog_needs(&journal, session, now));
    }
    let card = build_card(
        entry,
        home,
        dirty,
        now,
        since_secs,
        Sources {
            agents,
            needs,
            memo: &memo,
            memo_unreadable: topics_note.is_some(),
            reports: reports(
                &crate::events::EventLog::parse_bytes(&journal, crate::events::Cursor::default())
                    .events,
                now,
            ),
        },
    );
    let declarations = match journal_why {
        Some(why) => Declarations::Unreadable(why),
        // The world read the journal only in part: it could not say what any
        // seat declared, so no seat is named off a journal it distrusts.
        None if !entry.agent_state_is_exact() => Declarations::Partial,
        None => Declarations::Seats(declarations(entry, meta.as_ref().filter(|_| joined))),
    };
    let full = FullCard {
        card,
        uuid: world_uuid.unwrap_or(UNKNOWN).to_owned(),
        topics_note,
        declarations,
    };
    (
        full,
        crate::damage::memo(&memo).warning(&store.memo_path(), false),
    )
}

/// A classified source as its bytes plus the reason it could not be read.
/// Absent is a complete read of nothing, so it carries no reason.
fn whole(read: SourceRead) -> (Vec<u8>, Option<String>) {
    match read {
        SourceRead::Ready(bytes) => (bytes, None),
        SourceRead::Absent => (Vec::new(), None),
        SourceRead::Invalid(why) | SourceRead::Unreadable(why) => (Vec::new(), Some(why)),
    }
}

/// The seats whose declared state is `waiting-user` or `blocked`, in roster
/// order. The state and the declaration are the world's own: the state cell and
/// the typed [`crate::digest::Declaration`] of the event it reads. `meta` is the
/// joined meta, `None` once the session record is known to have changed.
fn declarations(entry: &SessionEntry, meta: Option<&Meta>) -> Vec<Declaration> {
    entry
        .agents
        .iter()
        .filter_map(|agent| {
            let state = WAITING_STATES
                .into_iter()
                .find(|word| agent.state.as_deref() == Some(*word))?;
            let view = match &agent.declaration {
                Some(crate::digest::Declaration::Made { reason, at, .. }) => view_for(
                    entry.session_uuid.as_deref(),
                    meta,
                    &agent.name,
                    &agent.reference,
                    (state, reason),
                    *at,
                ),
                _ => Err("no declaration recorded".to_owned()),
            };
            Some(Declaration {
                owner: agent.name.clone(),
                state: state.to_owned(),
                view,
            })
        })
        .collect()
}

/// A word that can sit between two `/` of a view token: ASCII letters, digits,
/// `.`, `_` and `-`.
fn is_plain(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// The view token of a declaration, or why none can be formed. `declared` is its
/// state and reason, `at` its second. The checks run in the order the token
/// reads: session, slot, launch id, then the declaration time.
///
/// `world_uuid` is the `session_id` of the world's entry; `meta` is a later
/// read of the same path, trusted for the roster and launch ids only while it
/// still names that session.
fn view_for(
    world_uuid: Option<&str>,
    meta: Option<&Meta>,
    name: &str,
    actor: &str,
    declared: (&str, &str),
    at: Option<i64>,
) -> Result<String, String> {
    let uuid = world_uuid.ok_or_else(|| "no session_id recorded".to_owned())?;
    if meta.and_then(Meta::session_id) != Some(uuid) {
        return Err(CHANGED.to_owned());
    }
    let slot = meta
        .and_then(|meta| meta.roster().iter().find(|seat| seat.name == name))
        .map(|seat| seat.slot.as_str())
        .filter(|slot| requests::is_slot(slot))
        .ok_or_else(|| format!("no roster slot recorded for {name}"))?;
    let launch = meta
        .and_then(|meta| meta.launch_id(slot))
        .filter(|launch| is_plain(launch))
        .ok_or_else(|| format!("no launch_id recorded for slot {slot}"))?;
    let at = at.ok_or_else(|| "declaration time unreadable".to_owned())?;
    let latest = state::Latest {
        value: declared.0.as_bytes().to_vec(),
        reason: declared.1.as_bytes().to_vec(),
        ts: Timestamp::from_epoch(at).to_string().into_bytes(),
    };
    Ok(view_token(uuid, slot, launch, actor, &latest))
}

/// The DISPLAY-ONLY view token of one declaration:
///
/// `view1/<session uuid>/<slot>/<launch id>/<ts>/<digest>`
///
/// `<digest>` is the first 16 hex characters of the SHA-256 over the seat's
/// current roster reference (`actor`, the name the `agents:` line carries), the
/// action word `state`, the declared state, the reason and `ts`, each followed
/// by one NUL byte. `ts` is the declaration's second rendered in UTC as
/// `YYYY-MM-DDTHH:MM:SSZ`. The token changes when the seat declares a different
/// state or reason.
///
/// It is a view, not an authority binding. A `state` event carries no launch id
/// and no event id, so `<launch id>` is the slot's CURRENT launch id as the meta
/// names it when ae reads, and two identical declarations made in one second
/// share a token. Nothing may take a token as proof of who declared or when
/// the declaring seat launched.
///
/// ```
/// use ae::brief::view_token;
/// use ae::state::Latest;
///
/// let latest = Latest {
///     value: b"waiting-user".to_vec(),
///     reason: b"pick one".to_vec(),
///     ts: b"2026-11-19T09:00:00Z".to_vec(),
/// };
/// let token = view_token("5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92", "main", "tok-1", "lead", &latest);
/// assert!(token.starts_with(
///     "view1/5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92/main/tok-1/2026-11-19T09:00:00Z/"
/// ));
/// let other = Latest { reason: b"pick two".to_vec(), ..latest };
/// assert_ne!(token, view_token("5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92", "main", "tok-1", "lead", &other));
/// ```
#[must_use]
pub fn view_token(
    session_uuid: &str,
    slot: &str,
    launch_id: &str,
    actor: &str,
    latest: &state::Latest,
) -> String {
    let mut input = Vec::new();
    let mut part = |bytes: &[u8]| {
        input.extend_from_slice(bytes);
        input.push(0);
    };
    part(actor.as_bytes());
    part(b"state");
    part(&latest.value);
    part(&latest.reason);
    part(&latest.ts);
    let digest: String = crate::install::sha256_hex(&input)
        .chars()
        .take(16)
        .collect();
    format!(
        "view1/{session_uuid}/{slot}/{launch_id}/{}/{digest}",
        String::from_utf8_lossy(&latest.ts)
    )
}

/// `--full` cards, most actionable first, ties broken by name: [`ordered`]'s order.
#[must_use]
pub fn ordered_full(mut cards: Vec<FullCard>) -> Vec<FullCard> {
    cards.sort_by(|left, right| by_urgency(&left.card, &right.card));
    cards
}

/// The whole output for `cards`, in the order given, one blank line between.
#[must_use]
pub fn render_full(cards: &[FullCard]) -> String {
    let mut out = String::new();
    for (index, full) in cards.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        push_full_card(&mut out, full);
    }
    out
}

/// Append one `--full` card: the default card's sections with no clip, every
/// dynamic field through [`clean_text`], and the two sections only `--full` has.
fn push_full_card(out: &mut String, full: &FullCard) {
    let card = &full.card;
    push_header(out, card, clean_text);
    out.push_str("  uuid: ");
    out.push_str(&clean_text(&full.uuid));
    out.push('\n');

    let goal = card.goal.as_deref().map(clean_text).unwrap_or_default();
    out.push_str("  goal: ");
    out.push_str(if goal.is_empty() { "none" } else { &goal });
    out.push('\n');

    out.push_str("  needs you:");
    if card.human_needs().next().is_none() {
        out.push_str(card.empty_section());
    }
    out.push('\n');
    for need in card.human_needs() {
        let (prefix, detail, fallback) = need_columns(need, clean_text);
        out.push_str(&prefix);
        out.push_str(if detail.is_empty() { fallback } else { &detail });
        out.push('\n');
    }

    push_orchestrator_waits(out, &card.orchestrator_waits, |prefix, question| {
        let question = if question.is_empty() {
            NO_REASON
        } else {
            question
        };
        format!("{prefix}{question}")
    });

    out.push_str("  topics:");
    if let Some(note) = &full.topics_note {
        let _ = write!(out, " {}", clean_text(note));
    } else if card.topics.is_empty() {
        out.push_str(card.empty_section());
    }
    out.push('\n');
    for topic in &card.topics {
        out.push_str("    ");
        push_padded(out, &clean_text(&topic.topic), 12);
        push_padded(out, &age(topic.age_secs), 6);
        push_padded(out, &clean_text(&topic.author), 14);
        out.push_str(&clean_text(&topic.text));
        out.push('\n');
    }

    out.push_str("  agents:");
    if card.agents.is_empty() {
        out.push_str(card.empty_section());
    }
    out.push('\n');
    for agent in &card.agents {
        out.push_str("    ");
        push_padded(out, &clean_text(&agent.name), 14);
        push_padded(out, &clean_text(&agent.profile), 14);
        push_padded(out, &clean_text(&agent.state), 14);
        push_padded(out, &age(agent.age_secs), 6);
        let reason = clean_text(&agent.reason);
        if !reason.is_empty() {
            out.push('"');
            out.push_str(&reason);
            out.push('"');
        }
        // A line whose last column is empty must not carry the padding of one.
        trim_line_end(out);
        out.push('\n');
    }

    push_instructions(out, &card.instructions, clean_text);
    push_told(out, card);
    push_instructions(out, &card.pending_briefs, |line| {
        format!("  {}", clean_text(line))
    });
    if let Some(reseat) = &card.requested_reseat {
        out.push_str("  ");
        out.push_str(&clean_text(reseat));
        out.push('\n');
    }
    push_reports(out, &card.reports);

    out.push_str("  declarations:");
    match &full.declarations {
        Declarations::Unreadable(why) => {
            let _ = writeln!(out, " unreadable ({})", clean_text(why));
        }
        Declarations::Partial => {
            out.push_str(" unavailable (the event journal was read only in part)\n");
        }
        Declarations::Seats(seats) if seats.is_empty() => out.push_str(" none waiting\n"),
        Declarations::Seats(seats) => {
            out.push('\n');
            for seat in seats {
                out.push_str("    ");
                push_padded(out, &clean_text(&seat.owner), 14);
                push_padded(out, &clean_text(&seat.state), 14);
                match &seat.view {
                    Ok(token) => out.push_str(&clean_text(token)),
                    Err(why) => {
                        let _ = write!(out, "unavailable ({})", clean_text(why));
                    }
                }
                out.push('\n');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AgentLine, Args, Card, Need, Target, TopicLine, card_for, clip, duration_secs, needs,
        ordered, parse, render, short_path, topic_lines,
    };
    use crate::attention::Reason;
    use crate::time::Timestamp;

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    /// The rows between `needs you:` and `topics:` of the one card in `rendered`.
    fn needs_section(rendered: &str) -> &str {
        let (_, below) = rendered.split_once("  needs you:\n").unwrap_or_default();
        below.split_once("  topics:").map_or("", |(needs, _)| needs)
    }

    fn card(name: &str) -> Card {
        Card {
            name: name.to_owned(),
            status: "running",
            main: Some("lead".to_owned()),
            attention: None,
            unanswered: None,
            unread_relays: None,
            ae_version: Some("2026.9.5".to_owned()),
            as_of: Timestamp::from_epoch(0),
            created_epoch: None,
            started_epoch: None,
            active_epoch: None,
            branch: Some("main".to_owned()),
            dirty: false,
            work_dir: Some("~/projects/ae".to_owned()),
            goal: Some("ship S1".to_owned()),
            topics: Vec::new(),
            agents: Vec::new(),
            needs: Vec::new(),
            orchestrator_waits: Vec::new(),
            reports: super::Reports::default(),
            degraded: false,
            memo_unreadable: false,
            instructions: Vec::new(),
            owed_instructions: Vec::new(),
            pending_briefs: Vec::new(),
            requested_reseat: None,
        }
    }

    /// Kills: a login or a stale seat that no longer counts, and an unmeasured tool that does.
    #[test]
    fn a_login_or_stale_instructions_need_repair_and_an_unmeasured_tool_does_not() {
        use crate::policy::Class;
        let owing = |class| {
            let mut card = card("ae");
            card.owed_instructions = vec![super::OwedSeat {
                name: "lead".to_owned(),
                class,
                recover: None,
            }];
            card
        };
        assert!(!card("ae").needs_repair());
        assert!(!owing(Class::Unmeasured).needs_repair());
        assert!(owing(Class::Stale).needs_repair());
        let mut login = card("ae");
        login.agents = vec![AgentLine {
            name: "lead".to_owned(),
            profile: "x".to_owned(),
            state: "working".to_owned(),
            age_secs: None,
            reason: String::new(),
            attention: None,
            observed_attention: None,
            login: false,
        }];
        assert!(!login.needs_repair());
        login.agents[0].login = true;
        assert!(login.needs_repair());
    }

    #[test]
    fn one_line_tells_every_old_debt_and_keeps_unmeasured_tools_apart() {
        use super::{OwedSeat, told};
        use crate::policy::Class;
        let seat = |name: &str, class| OwedSeat {
            name: name.to_owned(),
            class,
            recover: None,
        };
        let owed = |names: &[(&str, Class)]| {
            let rows: Vec<_> = names
                .iter()
                .map(|(name, class)| seat(name, *class))
                .collect();
            told(&rows)
        };
        assert_eq!(owed(&[]), None);
        assert_eq!(
            owed(&[("lead", Class::Stale), ("colead", Class::Spend)]).as_deref(),
            Some("2 seats hold instructions that are not proved current: lead, colead")
        );
        assert_eq!(
            owed(&[("scout", Class::Unmeasured), ("lead", Class::Unknown)]).as_deref(),
            Some(
                "1 seat holds instructions that are not proved current: lead; \
                 1 seat runs a tool whose instructions ae cannot measure: scout"
            )
        );
        let many: Vec<_> = (0..10)
            .map(|index| seat(&format!("w{index}"), Class::Unproved))
            .collect();
        assert_eq!(
            told(&many).as_deref(),
            Some(
                "10 seats hold instructions that are not proved current: \
                 w0, w1, w2, w3, w4, w5, w6, w7 and 2 more"
            )
        );
        let hostile = owed(&[("a\nb", Class::Stale)]).expect("a line");
        assert_eq!(hostile.lines().count(), 1);
    }

    #[test]
    fn a_bare_word_is_a_session_and_an_unknown_flag_is_a_usage_error() {
        assert_eq!(
            parse(&words(&["aedev"])),
            Ok(Args {
                target: Target::Named("aedev".to_owned()),
                since_secs: None,
                seat: None,
                full: false,
            })
        );
        assert!(parse(&words(&["--frobnicate"])).is_err());
        assert!(parse(&words(&["--full"])).is_ok_and(|args| args.full));
        // `--full` and `--seat` contradict each other, in either order, and `--full` stands
        // beside the fleet, a name and `--since`.
        assert!(parse(&words(&["--full", "--seat", "lead"])).is_err());
        assert!(parse(&words(&["--seat", "lead", "--full"])).is_err());
        assert!(parse(&words(&["--all", "--since", "2h", "--full"])).is_ok_and(|args| args.full));
        // Two names, or a name plus --all, is a contradiction rather than a
        // silent last-wins.
        assert!(parse(&words(&["one", "two"])).is_err());
        assert!(parse(&words(&["one", "--all"])).is_err());
    }

    #[test]
    fn since_reads_every_unit_and_refuses_anything_else() {
        assert_eq!(duration_secs("90"), Some(90));
        assert_eq!(duration_secs("45s"), Some(45));
        assert_eq!(duration_secs("30m"), Some(1_800));
        assert_eq!(duration_secs("2h"), Some(7_200));
        assert_eq!(duration_secs("3d"), Some(259_200));
        assert_eq!(duration_secs("1w"), Some(604_800));
        for refused in ["", "m", "-5", "2y", "1 h", "9223372036854775807d"] {
            assert_eq!(duration_secs(refused), None, "{refused}");
        }
        assert!(parse(&words(&["--since"])).is_err(), "no operand");
        assert!(parse(&words(&["--since", "soon"])).is_err());
    }

    #[test]
    fn the_header_leaves_out_what_ae_does_not_know_rather_than_printing_it_empty() {
        let mut bare = card("alpha");
        bare.ae_version = None;
        bare.branch = None;
        bare.work_dir = None;
        bare.goal = None;
        let rendered = render(&[bare]);
        let header = rendered.lines().next().unwrap_or_default();
        assert_eq!(
            header, "alpha · running · created - · started - · active -",
            "{rendered}"
        );
        assert!(
            !header.contains("··") && !header.ends_with(" ·"),
            "an absent segment must not leave its separator: {header}"
        );
        assert!(rendered.contains("  goal: none\n"), "{rendered}");
    }

    #[test]
    fn a_dirty_work_tree_marks_the_branch_and_a_clean_one_does_not() {
        let mut dirty = card("alpha");
        dirty.dirty = true;
        assert!(render(&[dirty]).starts_with(
            "alpha · running · ae 2026.9.5 · created - · started - · active - · main* · "
        ));
        assert!(render(&[card("alpha")]).contains(" · main · "));
    }

    #[test]
    fn the_header_uses_the_lists_three_lifecycle_ages() {
        let mut card = card("alpha");
        card.as_of = Timestamp::from_epoch(1_780_000_000);
        card.created_epoch = Some(1_780_000_000 - 172_800);
        card.started_epoch = Some(1_780_000_000 - 3_600);
        card.active_epoch = Some(1_780_000_000 - 14);

        assert!(render(&[card]).starts_with(
            "alpha · running · ae 2026.9.5 · created 2d ago · started 1h ago · active 14s ago"
        ));
    }

    #[test]
    fn every_empty_section_says_none_recorded_rather_than_vanishing() {
        let rendered = render(&[card("alpha")]);
        for section in [
            "  topics: none recorded",
            "  agents: none recorded",
            "  needs you: none recorded",
        ] {
            assert!(rendered.contains(section), "{section}: {rendered}");
        }
    }

    #[test]
    fn needs_you_contains_human_reasons_from_every_roster_seat() {
        let mut entry = card("alpha");
        entry.agents = vec![
            AgentLine {
                name: "lead".to_owned(),
                profile: "fable5".to_owned(),
                state: "waiting-user".to_owned(),
                age_secs: Some(720),
                reason: String::new(),
                attention: None,
                observed_attention: None,
                login: false,
            },
            AgentLine {
                name: "worker".to_owned(),
                profile: "gpt56luna".to_owned(),
                state: "blocked".to_owned(),
                age_secs: Some(600),
                reason: String::new(),
                attention: None,
                observed_attention: None,
                login: false,
            },
            AgentLine {
                name: "colead".to_owned(),
                profile: "gpt6astra".to_owned(),
                state: "blocked".to_owned(),
                age_secs: Some(300),
                reason: String::new(),
                attention: None,
                observed_attention: None,
                login: false,
            },
        ];
        entry.needs = vec![
            Need::Seat {
                owner: "lead".to_owned(),
                reason: Reason::WaitingUser,
                age_secs: Some(720),
                detail: "main decision".to_owned(),
            },
            Need::Seat {
                owner: "worker".to_owned(),
                reason: Reason::Blocked,
                age_secs: Some(600),
                detail: "worker blocker".to_owned(),
            },
            Need::Seat {
                owner: "colead".to_owned(),
                reason: Reason::Blocked,
                age_secs: Some(300),
                detail: "co-lead gate".to_owned(),
            },
            Need::Unanswered {
                kind: "ask".to_owned(),
                reference: "ae-20260907T000000Z-example".to_owned(),
                from: "lead".to_owned(),
                to: "colead".to_owned(),
                age_secs: 2_460,
                question: "does the strip pin orchestrator first?".to_owned(),
            },
        ];
        assert_eq!(entry.open_ask_count(), 1);
        let rendered = render(&[entry]);
        let needs = needs_section(&rendered);
        assert!(needs.contains("lead"), "{rendered}");
        assert!(needs.contains("main decision"), "{rendered}");
        assert!(needs.contains("colead"), "{rendered}");
        assert!(needs.contains("co-lead gate"), "{rendered}");
        assert!(needs.contains("worker blocker"), "{rendered}");
        assert!(!needs.contains("lead → colead"), "{rendered}");
        assert!(
            !needs.contains("does the strip pin orchestrator first?"),
            "{rendered}"
        );
    }

    /// R3/R4 on the card: a fresh `waiting-agent` is never a need; the classified
    /// `Blocked` contribution (the session's answer) is exactly `blocked`, and
    /// `claims_human` admits that one.
    #[test]
    fn a_fresh_waiting_agent_is_no_need_and_an_escalated_one_is_blocked() {
        let line = |attention: Option<Reason>| AgentLine {
            name: "lead".to_owned(),
            profile: "fable5".to_owned(),
            state: "waiting-agent".to_owned(),
            age_secs: Some(9_999),
            reason: "waiting on colead's gate".to_owned(),
            attention,
            observed_attention: None,
            login: false,
        };
        let now = Timestamp::from_epoch(0);
        let fresh = needs(
            &[line(None)],
            b"",
            crate::events::SessionKey::named("s"),
            now,
        );
        assert!(fresh.is_empty(), "fresh waiting-agent claims nobody");
        assert!(!fresh.iter().any(super::Need::claims_human));

        let escalated = needs(
            &[line(Some(Reason::Blocked))],
            b"",
            crate::events::SessionKey::named("s"),
            now,
        );
        assert_eq!(escalated.len(), 1);
        let Need::Seat { reason, detail, .. } = &escalated[0] else {
            panic!("a declared need: {escalated:?}");
        };
        assert_eq!(
            *reason,
            Reason::Blocked,
            "escalated reads as exactly blocked"
        );
        assert_eq!(detail, "waiting on colead's gate");
        assert!(escalated[0].claims_human());
    }

    /// The card consumes the SESSION's classification instead of recomputing the
    /// ceiling: current-and-over-cap is a `blocked` need even though its age is
    /// the only arithmetic the card could see, and the SAME declaration superseded
    /// by the answer to its own ask is no need at all (BLOCKER 1), while a
    /// peer's message leaves it current.
    #[test]
    fn the_card_takes_escalation_from_the_session_classification_not_its_own_math() {
        use crate::digest::Status;
        use crate::session::{DEFAULT_UNANSWERED_SECS, SessionRuntime, entry_for};

        let now = Timestamp::from_epoch(1_780_000_000);
        let stamp = |seconds_ago: i64| Timestamp::from_epoch(now.epoch() - seconds_ago).to_string();
        let declaration = |seconds_ago: i64| {
            format!(
                concat!(
                    r#"{{"ts":"{}","actor":"lead","action":"state","ref":"waiting-agent","#,
                    r#""summary":"waiting on colead's re-review"}}"#,
                    "\n"
                ),
                stamp(seconds_ago)
            )
        };

        let inbound = |action: &str, reference: &str| {
            format!(
                "{{\"ts\":\"{}\",\"actor\":\"colead\",\"action\":\"{action}\",\"ref\":\"{reference}\",\"target\":\"lead\",\"summary\":\"answer\"}}\n",
                stamp(10)
            )
        };
        let asked = format!(
            "{{\"ts\":\"{}\",\"actor\":\"lead\",\"action\":\"ask\",\"ref\":\"ae-1\",\"target\":\"colead\"}}\n",
            stamp(2_100)
        );
        for (tag, body, expected) in [
            ("current", declaration(2_000), true),
            (
                "superseded",
                format!("{asked}{}{}", declaration(2_000), inbound("reply", "ae-1")),
                false,
            ),
            (
                "held",
                format!("{}{}", declaration(2_000), inbound("send", "ae-1")),
                true,
            ),
        ] {
            let dir = std::env::temp_dir().join(format!("ae-brief-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch dir");
            std::fs::write(
                dir.join("meta"),
                "mode=local\norigin=/repo\nseat.main=lead\nprofile.main=claude\n",
            )
            .expect("a meta fixture");
            std::fs::write(dir.join("events.jsonl"), body).expect("an events fixture");
            let entry = entry_for(
                &dir,
                tag,
                &SessionRuntime::new(Status::Running),
                now,
                DEFAULT_UNANSWERED_SECS,
            );
            let card = card_for(&entry, &dir, None, false, now, None);
            let declared: Vec<&Need> = card
                .needs
                .iter()
                .filter(|need| matches!(need, Need::Seat { .. }))
                .collect();
            assert_eq!(
                !declared.is_empty(),
                expected,
                "{tag}: declared needs {declared:?}"
            );
            if expected {
                let Need::Seat { reason, .. } = declared[0] else {
                    unreachable!("filtered above");
                };
                assert_eq!(*reason, Reason::Blocked, "{tag}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_agent_with_no_reason_leaves_no_empty_quotes_and_no_trailing_space() {
        let mut entry = card("alpha");
        entry.agents = vec![
            AgentLine {
                name: "lead".to_owned(),
                profile: "fable5".to_owned(),
                state: "working".to_owned(),
                age_secs: Some(180),
                reason: String::new(),
                attention: None,
                observed_attention: None,
                login: false,
            },
            AgentLine {
                name: "brief".to_owned(),
                profile: "gpt56luna".to_owned(),
                state: "blocked".to_owned(),
                age_secs: Some(720),
                reason: "codex read".to_owned(),
                attention: Some(Reason::Blocked),
                observed_attention: None,
                login: false,
            },
        ];
        let rendered = render(&[entry]);
        assert!(
            rendered.contains("    lead          fable5        working       3m\n"),
            "{rendered}"
        );
        assert!(rendered.contains(r#""codex read""#), "{rendered}");
        assert!(!rendered.contains(r#""""#), "{rendered}");
        for line in rendered.lines() {
            assert!(!line.ends_with(' '), "trailing space: {line:?}");
        }
    }

    #[test]
    fn cards_order_by_attention_then_by_name() {
        let mut blocked = card("zeta");
        blocked.attention = Some(Reason::Blocked);
        blocked.needs.push(Need::Seat {
            owner: "lead".to_owned(),
            reason: Reason::Blocked,
            age_secs: None,
            detail: String::new(),
        });
        let mut dead = card("mid");
        dead.attention = Some(Reason::Dead);
        dead.needs.push(Need::Seat {
            owner: "lead".to_owned(),
            reason: Reason::Dead,
            age_secs: None,
            detail: String::new(),
        });
        let quiet = card("alpha");
        let order: Vec<String> = ordered(vec![quiet, blocked, dead])
            .into_iter()
            .map(|card| card.name)
            .collect();
        assert_eq!(order, ["mid", "zeta", "alpha"]);
    }

    #[test]
    fn two_cards_are_separated_by_exactly_one_blank_line() {
        let rendered = render(&[card("alpha"), card("zeta")]);
        assert!(
            rendered.contains("none recorded\n\nzeta · running"),
            "{rendered}"
        );
        assert!(!rendered.contains("\n\n\n"), "{rendered}");
    }

    #[test]
    fn topics_keep_the_latest_record_per_topic_and_since_drops_the_older_ones() {
        let now = Timestamp::parse("2026-09-06T12:00:00Z").expect("a timestamp");
        let file = concat!(
            "2026-09-06T09:00:00Z\tcl:lead\tdecision\tfirst call\n",
            "2026-09-06T11:30:00Z\tcl:lead\tdecision\tsecond call\n",
            "2026-09-06T04:00:00Z\tcl:brief\tparking\tresume here: renderer\n",
            "not-a-record\n",
        );
        let all = topic_lines(file.as_bytes(), now, None);
        assert_eq!(
            all.iter()
                .map(|line| line.topic.as_str())
                .collect::<Vec<_>>(),
            ["decision", "parking"],
            "newest topic first"
        );
        assert_eq!(all[0].text, "second call", "the LATEST record wins");
        let recent = topic_lines(file.as_bytes(), now, Some(3_600));
        assert_eq!(recent.len(), 1, "--since drops the older topic: {recent:?}");
        assert_eq!(recent[0].topic, "decision");
    }

    #[test]
    fn a_record_whose_timestamp_does_not_parse_is_kept_and_sorts_last() {
        let now = Timestamp::parse("2026-09-06T12:00:00Z").expect("a timestamp");
        let file = concat!(
            "not-a-time\tcl:lead\tbroken\tstill worth showing\n",
            "2026-09-06T11:30:00Z\tcl:lead\tdecision\treadable\n",
        );
        let lines = topic_lines(file.as_bytes(), now, Some(3_600));
        assert_eq!(
            lines
                .iter()
                .map(|line| line.topic.as_str())
                .collect::<Vec<_>>(),
            ["decision", "broken"],
            "an unreadable age is not a reason to drop the record: {lines:?}"
        );
        assert_eq!(lines[1].age_secs, None);
    }

    /// Each topic under its own name, filed `n` minutes ago.
    fn topics(ages: impl Iterator<Item = i64>) -> Vec<TopicLine> {
        let line = |n: i64| TopicLine {
            topic: format!("topic-{n}"),
            age_secs: Some(n * 60),
            author: "cl:lead".to_owned(),
            text: format!("text {n}"),
        };
        ages.map(line).collect()
    }

    /// Kills: a card without the cap, one that drops topics in silence, a count that is one off, and
    /// a last line on a card that shows every topic.
    #[test]
    fn a_card_shows_the_newest_ten_topics_and_names_the_command_for_the_rest() {
        for (held, last) in [
            (9, None),
            (10, None),
            (11, Some("    and 1 older topic: ae brief alpha --full\n")),
            (
                252,
                Some("    and 242 older topics: ae brief alpha --full\n"),
            ),
        ] {
            let mut entry = card("alpha");
            entry.topics = topics(1..=held);
            let rendered = render(&[entry]);
            let (_, below) = rendered.split_once("  topics:\n").expect("the topics");
            let (shown, _) = below.split_once("  agents:").expect("the agents");
            let rows = shown.matches(" cl:lead ").count();
            assert_eq!(rows, usize::try_from(held.min(10)).expect("a count"));
            assert!(shown.contains(" text 1\n"), "the newest: {shown}");
            assert_eq!(shown.contains(" text 10\n"), held >= 10, "{shown}");
            assert!(!shown.contains(" text 11\n"), "{shown}");
            let tail = shown.lines().last().expect("a last line");
            match last {
                Some(line) => assert!(shown.ends_with(line), "{shown}"),
                None => assert!(!tail.contains("older topic"), "{shown}"),
            }
        }
    }

    /// Kills: a cap that follows the order of the file, so that an old topic with a new record is
    /// hidden while an older record is shown.
    #[test]
    fn the_ten_topics_are_the_ones_with_the_newest_records() {
        let now = Timestamp::parse("2026-09-06T12:00:00Z").expect("a timestamp");
        let mut file = String::from("2026-09-01T09:00:00Z\tcl:lead\tparking\tfirst words\n");
        for n in 10..=30 {
            let row = format!("2026-09-06T10:{n}:00Z\tcl:lead\ttopic-{n}\ttext {n}\n");
            file.push_str(&row);
        }
        file.push_str("2026-09-06T10:15:30Z\tcl:lead\tlate\ta late record of an early minute\n");
        file.push_str("2026-09-06T11:00:00Z\tcl:lead\tparking\tresume here: now\n");
        let mut entry = card("alpha");
        entry.topics = topic_lines(file.as_bytes(), now, None);
        assert_eq!(entry.topics.len(), 23, "SETUP: parking, late and 21 topics");
        let rendered = render(&[entry]);
        assert!(rendered.contains("resume here: now"), "{rendered}");
        for n in 10..=30 {
            let shown = rendered.contains(&format!(" text {n}\n"));
            assert_eq!(shown, n >= 22, "topic-{n}: {rendered}");
        }
        assert!(!rendered.contains("a late record"), "{rendered}");
        assert!(rendered.contains("    and 13 older topics: "), "{rendered}");
    }

    /// Kills: what a person must do below the memo topics, in either form of the card.
    #[test]
    fn what_needs_a_person_stands_before_the_topics_in_both_cards() {
        let mut entry = card("alpha");
        entry.topics = topics(1..=12);
        entry.needs.push(Need::Seat {
            owner: "lead".to_owned(),
            reason: Reason::WaitingUser,
            age_secs: Some(60),
            detail: "pick one".to_owned(),
        });
        let full = super::render_full(&[super::FullCard {
            card: entry.clone(),
            uuid: "u".to_owned(),
            topics_note: None,
            declarations: super::Declarations::Seats(Vec::new()),
        }]);
        for shown in [&render(&[entry]), &full] {
            let at = |word: &str| shown.find(word).expect("a section");
            assert!(at("  goal: ") < at("  needs you:\n"), "{shown}");
            assert!(at("pick one") < at("  topics:\n"), "{shown}");
        }
        assert_eq!(full.matches(" cl:lead ").count(), 12, "{full}");
        assert!(!full.contains("older topic"), "{full}");
    }

    #[test]
    fn a_long_field_is_clipped_with_an_ellipsis_and_the_card_stays_within_its_width() {
        let mut entry = card("alpha");
        entry.goal = Some("g".repeat(400));
        entry.topics = vec![TopicLine {
            topic: "decision".to_owned(),
            age_secs: Some(60),
            author: "cl:lead".to_owned(),
            text: "t".repeat(400),
        }];
        let rendered = render(&[entry]);
        for line in rendered.lines() {
            assert!(
                line.chars().count() <= super::WIDTH,
                "{} chars: {line}",
                line.chars().count()
            );
        }
        assert!(rendered.contains('…'), "{rendered}");
    }

    #[test]
    fn a_600_character_reason_fits_thirteen_lines_because_5_plus_eleven_times_48_plus_96_is_629() {
        let mut parts = vec!["x".repeat(5)];
        parts.extend((0..11).map(|_| "x".repeat(48)));
        parts.push(format!("{}decision", "x".repeat(47)));
        let reason = parts.join(" ");
        assert_eq!(reason.chars().count(), 600);

        let owner = "o".repeat(64);
        let mut entry = card("alpha");
        entry.main = Some(owner.clone());
        entry.needs.push(Need::Seat {
            owner,
            reason: Reason::WaitingUser,
            age_secs: Some(99_999),
            detail: reason,
        });
        let rendered = render(&[entry]);
        let needs = needs_section(&rendered);
        assert!(needs.contains("decision"), "{rendered}");
        assert!(!needs.contains('…'), "{rendered}");
        assert_eq!(needs.lines().count(), 13, "{rendered}");
        assert!(
            rendered
                .lines()
                .all(|line| line.chars().count() <= super::WIDTH),
            "{rendered}"
        );
    }

    #[test]
    fn reports_show_the_newest_five_then_the_count_and_never_a_need() {
        let report = |id: &str, body: super::ReportBody| super::Report {
            agent: "lead".to_owned(),
            id: id.to_owned(),
            age_secs: Some(180),
            body_file: None,
            body,
        };
        let mut reporting = card("app");
        assert!(!super::render(&[reporting.clone()]).contains("reports to the orchestrator"));
        reporting.reports = super::Reports {
            shown: vec![
                report(
                    "report-20261220T201500Z-0000000a",
                    super::ReportBody::Whole("slice\nC green\u{1b}".to_owned()),
                ),
                report(
                    "report-20261220T201400Z-0000000b",
                    super::ReportBody::Unavailable("missing".to_owned()),
                ),
            ],
            older: 1,
        };
        let rows = "  reports to the orchestrator:\n\
                    \x20   lead          3m    report-20261220T201500Z-0000000a\n\
                    \x20   slice C green\n\
                    \x20   lead          3m    report-20261220T201400Z-0000000b\n\
                    \x20   (body missing)\n\
                    \x20   and 1 older\n";
        let default = super::render(&[reporting.clone()]);
        assert!(default.ends_with(rows), "{default}");
        assert_eq!(reporting.human_needs().count(), 0);
        let full = super::render_full(&[super::FullCard {
            card: reporting,
            uuid: "u".to_owned(),
            topics_note: None,
            declarations: super::Declarations::Seats(Vec::new()),
        }]);
        assert!(
            full.ends_with(&format!("{rows}  declarations: none waiting\n")),
            "{full}"
        );
    }

    #[test]
    fn a_blank_body_says_so_a_long_one_wraps_at_96_and_no_older_line_shows_at_zero() {
        let report = |id: &str, text: String| super::Report {
            agent: "lead".to_owned(),
            id: id.to_owned(),
            age_secs: Some(180),
            body_file: None,
            body: super::ReportBody::Whole(text),
        };
        let long = format!("{} {}", "a".repeat(96), "b".repeat(5));
        let mut reporting = card("app");
        reporting.reports = super::Reports {
            shown: vec![
                report("report-20261220T201500Z-0000000a", " \n\t ".to_owned()),
                report("report-20261220T201400Z-0000000b", long),
            ],
            older: 0,
        };
        let rows = format!(
            "  reports to the orchestrator:\n\
             \x20   lead          3m    report-20261220T201500Z-0000000a\n\
             \x20   (empty body)\n\
             \x20   lead          3m    report-20261220T201400Z-0000000b\n\
             \x20   {}\n\
             \x20   bbbbb\n",
            "a".repeat(96)
        );
        let rendered = super::render(&[reporting]);
        assert!(rendered.ends_with(&rows), "{rendered}");
    }

    #[test]
    fn a_report_body_is_read_only_from_its_own_name_in_messages() {
        let dir = std::env::temp_dir().join(format!("ae-brief-{}-reports", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("messages")).expect("a messages dir");
        let id = "report-20261220T201500Z-0000000a";
        let name = format!("{id}.send.0a1b2c.txt");
        std::fs::write(dir.join("messages").join(&name), "whole text").expect("a body");
        std::fs::write(dir.join("elsewhere.txt"), "not a body").expect("a stray file");
        let read = |body_file: Option<String>| {
            let mut reading = card("app");
            reading.reports.shown = vec![super::Report {
                agent: "lead".to_owned(),
                id: id.to_owned(),
                age_secs: None,
                body_file,
                body: super::ReportBody::Unread,
            }];
            super::read_report_bodies(&mut reading, &dir);
            reading.reports.shown.remove(0).body
        };
        let path = |name: &str| Some(dir.join("messages").join(name).display().to_string());
        assert_eq!(
            read(path(&name)),
            super::ReportBody::Whole("whole text".to_owned())
        );
        let refused = "refused: not this report's body in this session's messages";
        for wrong in [
            Some(dir.join("elsewhere.txt").display().to_string()),
            path(&format!("{id}.ask.0a1b2c.txt")),
            path("report-20261220T201500Z-0000000b.send.0a1b2c.txt"),
            path(&format!("{id}.send.0A1B2C.txt")),
            path(&format!("{id}.send.0a1b2.txt")),
            path(&format!("{id}.send.0a1b2c.md")),
        ] {
            assert_eq!(
                read(wrong.clone()),
                super::ReportBody::Unavailable(refused.to_owned()),
                "{wrong:?}"
            );
        }
        assert_eq!(
            read(path(&format!("{id}.send.ffffff.txt"))),
            super::ReportBody::Unavailable("missing".to_owned())
        );
        assert_eq!(
            read(None),
            super::ReportBody::Unavailable("not recorded".to_owned())
        );
        let over = format!("{id}.send.abcdef.txt");
        let cap = crate::send::REPORT_BODY_CAP;
        std::fs::write(dir.join("messages").join(&over), "x".repeat(cap + 1)).expect("a long body");
        assert_eq!(
            read(path(&over)),
            super::ReportBody::Unavailable(format!("over {cap} bytes"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wait_on_the_orchestrator_has_its_own_section_and_claims_no_human() {
        let mut waiting = card("app");
        assert!(!super::render(&[waiting.clone()]).contains("needs the orchestrator"));
        waiting.orchestrator_waits = vec![
            super::OrchestratorWait {
                owner: "lead".to_owned(),
                age_secs: Some(180),
                question: "keep\nslice A\u{1b} local".to_owned(),
            },
            super::OrchestratorWait {
                owner: "colead".to_owned(),
                age_secs: None,
                question: String::new(),
            },
        ];
        let rows = "  needs the orchestrator:\n\
                    \x20   lead          3m    keep slice A local\n\
                    \x20   colead        -     no reason given\n";
        let section = format!("  needs you: none recorded\n{rows}");
        let default = super::render(&[waiting.clone()]);
        assert!(
            default.contains(&format!("{section}  topics:")),
            "{default}"
        );
        assert_eq!(waiting.human_needs().count(), 0);
        let full = super::render_full(&[super::FullCard {
            card: waiting,
            uuid: "u".to_owned(),
            topics_note: None,
            declarations: super::Declarations::Seats(Vec::new()),
        }]);
        assert!(full.contains(&format!("{section}  topics:")), "{full}");
    }

    #[test]
    fn hostile_controls_in_a_need_are_cleaned_before_wrapping() {
        let mut entry = card("alpha");
        entry.needs.push(Need::Seat {
            owner: "lead".to_owned(),
            reason: Reason::Blocked,
            age_secs: Some(60),
            detail: "choose\r\nblue \u{1b}[31mdecision".to_owned(),
        });
        let rendered = render(&[entry]);
        assert!(rendered.contains("choose blue [31mdecision"), "{rendered}");
        assert!(
            rendered
                .chars()
                .filter(|ch| *ch != '\n')
                .all(|ch| !ch.is_control()),
            "{rendered:?}"
        );
    }

    #[test]
    fn clip_counts_characters_never_bytes() {
        // A byte cut here would panic on a multi-byte boundary rather than
        // shorten anything.
        assert_eq!(clip(Some("ααααα"), "", 3), "αα…");
        assert_eq!(clip(Some("αα"), "", 8), "αα");
        assert_eq!(clip(None, "none", 8), "none");
        assert_eq!(clip(Some(""), "none", 8), "none");
    }

    #[test]
    fn hostile_bytes_still_leave_one_line_per_topic() {
        // The PARSER's totality is proven at its home
        // (`memo::no_byte_sequence_makes_the_record_parser_panic`). What is
        // proven here is what this consumer adds on top of it: a timestamp that
        // does not parse, a topic that repeats, and a `--since` window must
        // still leave exactly one line per topic.
        let now = Timestamp::parse("2026-09-06T12:00:00Z").expect("a timestamp");
        let mut seed = 0x2026_0906_u64;
        let mut soup = Vec::new();
        for _ in 0..512 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            #[allow(clippy::cast_possible_truncation, reason = "a byte is what this wants")]
            soup.push((seed >> 33) as u8);
        }
        let containers: [&[u8]; 5] = [
            b"",
            b"\t\t\t\n\t\t\t",
            b"not-a-time\thuman\tt\tx\nnot-a-time\thuman\tt\ty",
            b"9223372036854775807\thuman\tt\tx\n-9223372036854775808\thuman\tt\ty",
            &soup,
        ];
        for container in containers {
            for window in [None, Some(0), Some(3_600), Some(i64::MAX)] {
                let lines = topic_lines(container, now, window);
                let mut topics: Vec<&str> = lines.iter().map(|line| line.topic.as_str()).collect();
                let before = topics.len();
                topics.sort_unstable();
                topics.dedup();
                assert_eq!(before, topics.len(), "a topic was rendered twice");
            }
        }
    }

    #[test]
    fn a_degraded_card_says_unknown_where_a_complete_one_says_none_recorded() {
        // THE DISTINCTION THE CARD RESTS ON. `none recorded` is a claim about
        // the session; a record ae could not fully read supports no such claim.
        let complete = render(&[card("alpha")]);
        assert!(complete.contains("  topics: none recorded\n"), "{complete}");
        assert!(!complete.contains("degraded"), "{complete}");

        let mut lost = card("alpha");
        lost.degraded = true;
        let rendered = render(&[lost]);
        for section in [
            "  topics: unknown\n",
            "  agents: unknown\n",
            "  needs you: unknown\n",
        ] {
            assert!(rendered.contains(section), "{section}: {rendered}");
        }
        assert!(
            rendered
                .lines()
                .next()
                .is_some_and(|line| line.ends_with(" · degraded")),
            "the header carries the caveat last: {rendered}"
        );
    }

    #[test]
    fn a_memo_that_cannot_be_read_is_said_out_loud_not_rendered_as_an_empty_memory() {
        let mut unreadable = card("alpha");
        unreadable.memo_unreadable = true;
        let rendered = render(&[unreadable]);
        assert!(rendered.contains("  topics: unreadable\n"), "{rendered}");
        // And it is NOT the same claim as a degraded record: the memo is not
        // part of what the world reads.
        assert!(!rendered.contains("degraded"), "{rendered}");
    }

    #[test]
    fn a_work_dir_under_home_shortens_and_one_that_only_shares_a_prefix_does_not() {
        let home = std::path::Path::new("/Users/x");
        assert_eq!(
            short_path("/Users/x/projects/ae", Some(home)),
            "~/projects/ae"
        );
        assert_eq!(short_path("/Users/x", Some(home)), "~");
        assert_eq!(
            short_path("/Users/xavier/ae", Some(home)),
            "/Users/xavier/ae",
            "a shared prefix is not containment"
        );
        assert_eq!(short_path("/srv/ae", Some(home)), "/srv/ae");
        assert_eq!(short_path("/Users/x/ae", None), "/Users/x/ae");
    }
    // ── `--full` ────────────────────────────────────────────────────────────

    use super::{
        Declaration, Declarations, FullCard, ordered_full, render_full, view_for, view_token, whole,
    };
    use crate::digest::{AgentEntry, SessionEntry, Status};
    use crate::meta::Meta;
    use crate::state::Latest;
    use crate::store::SourceRead;

    const UUID: &str = "5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92";

    fn latest(value: &str, reason: &str, ts: &str) -> Latest {
        Latest {
            value: value.as_bytes().to_vec(),
            reason: reason.as_bytes().to_vec(),
            ts: ts.as_bytes().to_vec(),
        }
    }

    fn meta(rows: &str) -> Meta {
        Meta::parse(rows)
    }

    #[test]
    fn the_view_digest_is_the_sha256_of_five_nul_ended_parts() {
        // The expected digest comes from `shasum -a 256` over
        // `lead\0state\0waiting-user\0pick one\02026-11-19T09:00:00Z\0`, not from this code.
        let base = latest("waiting-user", "pick one", "2026-11-19T09:00:00Z");
        assert_eq!(
            view_token(UUID, "main", "tok-1", "lead", &base),
            format!("view1/{UUID}/main/tok-1/2026-11-19T09:00:00Z/80463c55cc58ab69")
        );
        // Each hashed part moves the token; the unhashed identity parts only show.
        let token = |slot: &str, actor: &str, latest: &Latest| {
            view_token(UUID, slot, "tok-1", actor, latest)
        };
        let reference = token("main", "lead", &base);
        for other in [
            token("main", "scribe", &base),
            token(
                "main",
                "lead",
                &latest("blocked", "pick one", "2026-11-19T09:00:00Z"),
            ),
            token(
                "main",
                "lead",
                &latest("waiting-user", "pick two", "2026-11-19T09:00:00Z"),
            ),
            token(
                "main",
                "lead",
                &latest("waiting-user", "pick one", "2026-11-19T09:00:01Z"),
            ),
        ] {
            assert_ne!(reference, other);
        }
        assert_ne!(reference, token("worker.0", "lead", &base));
    }

    const AT: i64 = 1_795_078_800; // 2026-11-19T09:00:00Z

    #[test]
    fn a_view_names_the_first_part_ae_cannot_supply_in_the_order_the_token_reads() {
        let declared = ("blocked", "stuck");
        let complete = format!("session_id={UUID}\nseat.main=lead\nlaunch_id.main=tok-1\n");
        let ok = |meta: &Meta| view_for(Some(UUID), Some(meta), "lead", "lead", declared, Some(AT));
        assert_eq!(
            ok(&meta(&complete)),
            Ok(view_token(
                UUID,
                "main",
                "tok-1",
                "lead",
                &latest("blocked", "stuck", "2026-11-19T09:00:00Z")
            ))
        );

        let why = |rows: &str, name: &str, at: Option<i64>| {
            view_for(Some(UUID), Some(&meta(rows)), name, name, declared, at).expect_err("no view")
        };
        // The world's entry names no uuid: no session_id, whatever a later read says.
        assert_eq!(
            view_for(
                None,
                Some(&meta(&complete)),
                "lead",
                "lead",
                declared,
                Some(AT)
            ),
            Err("no session_id recorded".to_owned())
        );
        // A session replaced since the world was read lends nothing to the old card: no
        // meta now, no uuid now, another uuid now, a malformed one and two rows.
        let replaced = "session record changed since it was read".to_owned();
        assert_eq!(
            view_for(Some(UUID), None, "lead", "lead", declared, Some(AT)),
            Err(replaced.clone())
        );
        for rows in [
            "seat.main=lead\nlaunch_id.main=tok-1\n".to_owned(),
            "session_id=11111111-2222-4333-8444-555555555555\nseat.main=lead\nlaunch_id.main=tok-1\n"
                .to_owned(),
            "session_id=nope\nseat.main=lead\nlaunch_id.main=tok-1\n".to_owned(),
            format!("session_id={UUID}\nsession_id={UUID}\nseat.main=lead\nlaunch_id.main=tok-1\n"),
        ] {
            assert_eq!(why(&rows, "lead", Some(AT)), replaced, "{rows}");
        }
        // The uuid is checked before the slot, the slot before the launch id.
        assert_eq!(
            why(
                &format!("session_id={UUID}\nlaunch_id.main=tok-1\n"),
                "lead",
                Some(AT)
            ),
            "no roster slot recorded for lead"
        );
        assert_eq!(
            why(
                &format!("session_id={UUID}\nseat.main=lead\n"),
                "lead",
                Some(AT)
            ),
            "no launch_id recorded for slot main"
        );
        // A launch id that is not a plain word cannot sit between two slashes.
        for launch in ["a b", "a/b", "tok\u{1b}1"] {
            let rows = format!("session_id={UUID}\nseat.main=lead\nlaunch_id.main={launch}\n");
            assert_eq!(
                why(&rows, "lead", Some(AT)),
                "no launch_id recorded for slot main",
                "{launch:?}"
            );
        }
        // A declaration the world dated not at all has no time to name.
        assert_eq!(why(&complete, "lead", None), "declaration time unreadable");
    }

    #[test]
    fn a_source_is_whole_unreadable_or_a_complete_read_of_nothing() {
        assert_eq!(
            whole(SourceRead::Ready(b"x".to_vec())),
            (b"x".to_vec(), None)
        );
        assert_eq!(whole(SourceRead::Absent), (Vec::new(), None));
        assert_eq!(
            whole(SourceRead::Invalid("a directory".to_owned())),
            (Vec::new(), Some("a directory".to_owned()))
        );
        assert_eq!(
            whole(SourceRead::Unreadable("denied".to_owned())),
            (Vec::new(), Some("denied".to_owned()))
        );
    }

    fn seat(reference: &str, name: &str, state: Option<&str>) -> AgentEntry {
        AgentEntry {
            reference: reference.to_owned(),
            name: name.to_owned(),
            state: state.map(str::to_owned),
            ..AgentEntry::default()
        }
    }

    fn made(reason: &str, at: Option<i64>) -> crate::digest::Declaration {
        crate::digest::Declaration::Made {
            reason: reason.to_owned(),
            at,
            on: None,
            overdue: false,
            missing: false,
            moved: None,
        }
    }

    #[test]
    fn only_a_wait_on_the_role_is_listed_as_needing_the_orchestrator() {
        let mut entry = SessionEntry::new("s", Status::Running);
        entry.agents = [
            ("lead", Some("@orchestrator")),
            ("colead", Some("lead")),
            ("scribe", Some("@other")),
            ("critic", Some("other:lead")),
            ("quiet", None),
        ]
        .iter()
        .map(|(name, on)| {
            let mut declaration = made("which slice first?", Some(AT));
            if let crate::digest::Declaration::Made { on: target, .. } = &mut declaration {
                *target = on.map(|raw| crate::wait_on::Target::parse(raw, "s").expect(raw));
            }
            AgentEntry {
                declaration: Some(declaration),
                ..seat(name, name, Some("waiting-agent"))
            }
        })
        .collect();
        assert_eq!(
            super::orchestrator_waits(&entry, Timestamp::from_epoch(AT + 180)),
            [super::OrchestratorWait {
                owner: "lead".to_owned(),
                age_secs: Some(180),
                question: "which slice first?".to_owned(),
            }]
        );
    }

    #[test]
    fn only_a_seat_the_world_calls_waiting_or_blocked_makes_a_row_off_the_worlds_own_declaration() {
        let mut entry = SessionEntry::new("s", Status::Running);
        entry.session_uuid = Some(UUID.to_owned());
        // The world's states and declarations, as the agent lines print them.
        let rows = [
            ("lead", Some("waiting-user"), Some(made("choose", Some(AT)))),
            ("scribe", Some("blocked"), Some(made("no claim", None))),
            ("colead", Some("working"), Some(made("reviewing", Some(AT)))),
            ("quiet", None, None),
            ("odd", Some("blocked"), None),
        ];
        entry.agents = rows
            .iter()
            .map(|(name, state, declaration)| AgentEntry {
                declaration: declaration.clone(),
                ..seat(name, name, *state)
            })
            .collect();
        let found = super::declarations(&entry, None);
        // Roster order. No row for a seat the world calls working or with no state.
        assert_eq!(
            found
                .iter()
                .map(|row| (row.owner.as_str(), row.state.as_str()))
                .collect::<Vec<_>>(),
            [
                ("lead", "waiting-user"),
                ("scribe", "blocked"),
                ("odd", "blocked")
            ]
        );
        // Without the joined meta the views say why they cannot be formed.
        let changed = Err("session record changed since it was read".to_owned());
        assert_eq!(found[0].view, changed);
        assert_eq!(found[1].view, changed);
        // A state with no declaration behind it is a row that says so, never a drop.
        assert_eq!(found[2].view, Err("no declaration recorded".to_owned()));
    }

    #[test]
    fn the_world_alone_supplies_each_agent_line_its_state_reason_and_age() {
        let mut entry = SessionEntry::new("s", Status::Running);
        entry.agents = vec![
            AgentEntry {
                declaration: Some(made("pick one", Some(AT - 125))),
                ..seat("lead", "lead", Some("waiting-user"))
            },
            AgentEntry {
                declaration: Some(crate::digest::Declaration::Absent),
                ..seat("quiet", "quiet", None)
            },
        ];
        let now = Timestamp::from_epoch(AT);
        let lines = super::agent_lines_from_world(&entry, now);
        assert_eq!(
            (
                lines[0].state.as_str(),
                lines[0].reason.as_str(),
                lines[0].age_secs
            ),
            ("waiting-user", "pick one", Some(125))
        );
        assert_eq!(
            (
                lines[1].state.as_str(),
                lines[1].reason.as_str(),
                lines[1].age_secs
            ),
            ("-", "", None)
        );
        // A world that read the journal only in part says `unknown` and quotes nothing.
        let mut partial = SessionEntry::degraded("s", Status::Running);
        partial.agents = entry.agents.clone();
        let lines = super::agent_lines_from_world(&partial, now);
        assert!(
            lines
                .iter()
                .all(|line| line.state == "unknown" && line.reason.is_empty())
        );
    }

    #[test]
    fn a_journal_the_world_read_only_in_part_names_no_declaration() {
        let partial = full("part", UUID, Declarations::Partial);
        let rendered = render_full(&[partial]);
        assert!(
            rendered.ends_with(
                "\n  declarations: unavailable (the event journal was read only in part)\n"
            ),
            "{rendered}"
        );
        assert!(
            !rendered.contains("view1/") && !rendered.contains("none waiting"),
            "{rendered}"
        );
    }

    fn full(name: &str, uuid: &str, declarations: Declarations) -> FullCard {
        FullCard {
            card: card(name),
            uuid: uuid.to_owned(),
            topics_note: None,
            declarations,
        }
    }

    #[test]
    fn a_full_card_prints_the_uuid_each_label_and_each_row_on_one_line() {
        let mut waiting = full(
            "alpha",
            UUID,
            Declarations::Seats(vec![
                Declaration {
                    owner: "lead".to_owned(),
                    state: "waiting-user".to_owned(),
                    view: Ok("view1/x/main/tok-1/2026-11-19T09:00:00Z/0123456789abcdef".to_owned()),
                },
                Declaration {
                    owner: "scribe".to_owned(),
                    state: "blocked".to_owned(),
                    view: Err("no launch_id recorded for slot spawned.0".to_owned()),
                },
            ]),
        );
        waiting.card.goal = Some("a  goal\twith\u{1b}[0m runs".to_owned());
        let rendered = render_full(&[waiting]);
        assert_eq!(
            rendered,
            format!(
                "alpha · running · ae 2026.9.5 · created - · started - · active - · main · ~/projects/ae\n\
                 \x20 uuid: {UUID}\n\
                 \x20 goal: a goal with [0m runs\n\
                 \x20 needs you: none recorded\n\
                 \x20 topics: none recorded\n\
                 \x20 agents: none recorded\n\
                 \x20 declarations:\n\
                 \x20   lead          waiting-user  view1/x/main/tok-1/2026-11-19T09:00:00Z/0123456789abcdef\n\
                 \x20   scribe        blocked       unavailable (no launch_id recorded for slot spawned.0)\n"
            )
        );

        // Each label stands alone, and an unknown uuid is the word.
        let mut labelled = full(
            "beta",
            "unknown",
            Declarations::Unreadable("a directory".to_owned()),
        );
        labelled.topics_note = Some("unreadable (a\u{1b}fifo)".to_owned());
        let rendered = render_full(&[labelled]);
        assert!(rendered.contains("\n  uuid: unknown\n"), "{rendered}");
        assert!(
            rendered.contains("\n  topics: unreadable (a fifo)\n"),
            "{rendered}"
        );
        assert!(
            rendered.ends_with("\n  declarations: unreadable (a directory)\n"),
            "{rendered}"
        );

        let quiet = full("gamma", UUID, Declarations::Seats(Vec::new()));
        assert!(render_full(&[quiet]).ends_with("\n  declarations: none waiting\n"));
    }

    #[test]
    fn full_cards_sort_like_default_cards_and_sit_one_blank_line_apart() {
        let mut urgent = full("zulu", UUID, Declarations::Seats(Vec::new()));
        urgent.card.needs = vec![Need::Seat {
            owner: "lead".to_owned(),
            reason: Reason::WaitingUser,
            age_secs: Some(5),
            detail: "decide".to_owned(),
        }];
        let calm_a = full("alpha", UUID, Declarations::Seats(Vec::new()));
        let calm_b = full("bravo", UUID, Declarations::Seats(Vec::new()));
        let sorted = ordered_full(vec![calm_b, urgent, calm_a]);
        assert_eq!(
            sorted
                .iter()
                .map(|full| full.card.name.as_str())
                .collect::<Vec<_>>(),
            ["zulu", "alpha", "bravo"]
        );
        let rendered = render_full(&sorted);
        assert_eq!(rendered.matches("\n\n").count(), 2, "{rendered}");
        assert!(
            rendered.contains("  needs you:\n    lead          waiting-user  5s    decide\n"),
            "{rendered}"
        );
    }

    #[test]
    fn full_never_wraps_or_clips_a_need_the_default_card_wraps() {
        let reason = "word ".repeat(80);
        let mut wide = full("wide", UUID, Declarations::Seats(Vec::new()));
        wide.card.needs = vec![Need::Seat {
            owner: "lead".to_owned(),
            reason: Reason::Blocked,
            age_secs: None,
            detail: reason.clone(),
        }];
        let rendered = render_full(&[wide.clone()]);
        let row = rendered
            .lines()
            .find(|line| line.starts_with("    lead"))
            .expect("the need row");
        assert!(row.ends_with(reason.trim()), "{row}");
        assert!(!row.contains('…'));
        // The very same card, rendered by the default path, wraps it.
        assert!(
            !render(&[wide.card])
                .lines()
                .any(|line| line.ends_with(reason.trim()))
        );
    }

    #[test]
    fn a_pending_brief_line_names_the_seat_and_the_blocker_in_both_cards() {
        let line = super::pending_line(
            "scr\tibe",
            "the pane shows an unrecognised question (pane text, data only): \"Sync?\"\u{1b}[2K",
        );
        assert_eq!(
            line,
            "  scr ibe brief pending: the pane shows an unrecognised question (pane text, data only): \"Sync?\" [2K"
        );
        assert!(!line.contains('\u{1b}'));

        let mut default = card("alpha");
        default.pending_briefs = vec![line.clone()];
        let rendered = render(&[default]);
        let rows: Vec<&str> = rendered.lines().collect();
        let at = rows.iter().position(|row| *row == line).expect("the line");
        let agents = rows.iter().position(|row| row.starts_with("  agents:"));
        let needs = rows.iter().position(|row| row.starts_with("  needs you:"));
        assert!(needs.is_some() && needs < agents, "{rendered}");
        assert!(agents < Some(at), "{rendered}");

        let mut whole = full("alpha", UUID, Declarations::Seats(Vec::new()));
        whole.card.pending_briefs = vec![line.clone()];
        assert!(render_full(&[whole]).lines().any(|row| row == line));
        assert!(!render(&[card("beta")]).contains("brief pending"));
    }

    #[test]
    fn a_requested_reseat_line_is_clipped_on_a_default_card_and_cleaned_whole_in_full() {
        let tail = "w".repeat(120);
        let raw = format!("requested reseat refused:\n\t\x1b{tail} end");
        let clean = format!("requested reseat refused: {tail} end");

        let mut short_card = card("alpha");
        short_card.requested_reseat = Some(clean.clone());
        let rendered = render(&[short_card]);
        let line = rendered
            .lines()
            .find(|line| line.starts_with("  requested reseat refused: "))
            .expect("the requested reseat line");
        assert_eq!(line.chars().count(), super::WIDTH, "{line}");
        assert!(line.ends_with('…'), "{line}");
        assert!(!line.contains("end"), "{line}");

        let mut wide_full = full("alpha", UUID, Declarations::Seats(Vec::new()));
        wide_full.card.requested_reseat = Some(raw);
        let full_rendered = render_full(&[wide_full]);
        let full_line = full_rendered
            .lines()
            .find(|line| line.starts_with("  requested reseat refused: "))
            .expect("the requested reseat line in full");
        assert_eq!(full_line, format!("  {clean}"));
        assert!(!full_line.contains('\x1b'));
    }
}
