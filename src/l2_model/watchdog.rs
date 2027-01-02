//! The watchdog's per-agent decisions — the pure classification the daemon loop
//! makes each cycle over normalized pane observations.
//!
//! No tmux, no I/O, no clock: the loop gathers observations (a pane's foreground
//! command, whether an agent process runs beneath it, its recent rendered output)
//! and delivers effects (a nudge through the session's own `send` helper, the
//! tmux status options); THIS module only decides.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::events::{AlertMeaning, Event, Identity, SessionKey};
use crate::procs::Descendancy;

#[cfg(test)]
#[path = "watchdog/agylimit_spec.rs"]
mod agylimit_spec;
#[cfg(test)]
#[path = "watchdog/codexapproval_spec.rs"]
mod codexapproval_spec;
#[cfg(test)]
#[path = "watchdog/desk_watchdog_spec.rs"]
mod desk_watchdog_spec;
#[cfg(test)]
#[path = "watchdog/muse_standing_tests.rs"]
mod muse_standing_tests;
#[cfg(test)]
#[path = "watchdog/muse_task_tests.rs"]
mod muse_task_tests;
#[cfg(test)]
#[path = "watchdog/probeecho_spec.rs"]
mod probeecho_spec;
#[cfg(test)]
#[path = "watchdog/proof225_spec.rs"]
mod proof225_spec;
#[cfg(test)]
#[path = "watchdog/protowd_spec.rs"]
mod protowd_spec;
#[cfg(test)]
#[path = "watchdog/quiet225_spec.rs"]
mod quiet225_spec;
#[cfg(test)]
#[path = "watchdog/reachseat_spec.rs"]
mod reachseat_spec;
#[cfg(test)]
#[path = "watchdog/sleepgap_spec.rs"]
mod sleepgap_spec;
#[cfg(test)]
#[path = "watchdog/sweepcalm_spec.rs"]
mod sweepcalm_spec;

/// The shell-name predicate lives in [`crate::procs`]; this path keeps it for
/// the callers that name it through the watchdog.
pub use crate::procs::command_is_shell;

/// Whether a pane's agent has DIED — dropped to a bare shell with no agent
/// process beneath it.
#[must_use]
pub fn classify_dead(current_command: &str, descendant: Descendancy) -> bool {
    command_is_shell(current_command) && matches!(descendant, Descendancy::Absent)
}

/// Which class of upstream trouble a pane shows: a TRANSIENT throttle clears
/// upstream on its own; the vendor's usage limit waits for a reset or re-login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Throttle {
    /// Transient rate limiting or overload — upstream recovers on its own.
    Throttled,
    /// The vendor's own usage limit, which persists until a reset or a
    /// re-login.
    LimitReached,
}

/// The TRANSIENT heads keyed by agent BINARY, MEASURED from each tool's own
/// error row, and kept when an older version drew them. Each is a START of the
/// row's text: claude 2.1.281 classifies an API error by its `API Error`
/// prefix, and codex 0.156.1 draws its error's Display string. A 429, a 503,
/// an overload and an unreachable API server book; a 500 does not. The
/// unreachable server is issue #350's measured row (`API Error: Can not reach
/// the API server — check your internet or DNS (ENOTFOUND)`).
const CLAUDE_TRANSIENT: &[&str] = &[
    "API Error: Server is temporarily limiting requests",
    "API Error: Request rejected (429)",
    "API Error: Repeated 529 Overloaded errors",
    "API Error: 503 Service Unavailable",
    "API Error: Overloaded",
    "API Error: Can not reach the API server",
    "API Error: Connection to the API was lost (ECONNRESET)",
    "API Error: 529 Overloaded",
    "API Error: Can't reach the API server",
    "API Error: Connection refused",
    "API Error: Connection dropped",
    "API Error: Connection lost mid-response",
];
const CODEX_TRANSIENT: &[&str] = &[
    "rate limit exceeded",
    "exceeded retry limit, last status: 429 Too Many Requests",
    "exceeded retry limit, last status: 503 Service Unavailable",
    "unexpected status 429 Too Many Requests",
    "unexpected status 503 Service Unavailable",
    "Selected model is at capacity",
    "Rate limit exceeded",
    "RateLimitError",
    "ratelimit_exceeded",
];

/// The USAGE-LIMIT phrases keyed by agent BINARY, MEASURED from each tool's own
/// strings. No measurement, no phrase, and a phrase an older version drew is
/// kept rather than dropped. Each is a START of the notice's text: claude
/// 2.1.281 classifies its own limit messages by exactly these prefixes
/// (`You've hit your` covers every limit name it composes), and codex
/// 0.156.1 spells `You’ve` with U+2019 where older builds wrote an ASCII `'`.
const CLAUDE_LIMIT: &[&str] = &[
    "You've hit your",
    "You've reached your",
    "You're out of usage credits",
    "Your org is out of usage",
    "usage limit reached",
];
const CODEX_LIMIT: &[&str] = &[
    "You’ve hit your usage limit",
    "You've hit your usage limit",
    "You've reached your usage limit",
    "Usage limit reached. You've reached your usage limit",
    "Quota exceeded. Check your plan",
];
/// Muse 1.2.1 draws its quota banner as `Usage limit reached · /upgrade`
/// (U+00B7 past the phrase end) and every refused turn as
/// `model failed: API error 429 [request_id=…]` with server text after the
/// code; both ASCII, no U+2019. The `transport error` sibling is transient,
/// not limit, and stays out.
const MUSE_LIMIT: &[&str] = &["Usage limit reached", "model failed: API error 429"];

/// `OpenCode` 1.19.3 on its free tier draws the limit in its spinner footer, the
/// retry time inside brackets: `Free usage exceeded, subscribe to Go [retrying
/// in 16h 10m attempt #1]`.
const OPENCODE_LIMIT: &[&str] = &["Free usage exceeded"];

/// Antigravity (`agy`) 1.5.0 classifies a refused turn as `individual quota
/// reached` (a lowercase literal of its own) and the row it draws is `⚠`, one
/// space, then the server's words: `Individual quota reached. Please upgrade
/// your subscription to increase your limits. Resets in 162h20m6s.`, with the
/// client's `Error ID:` row under it (the human's row, 2026-11-04; the
/// sentence after the head is server text, so only the head is matched). The
/// countdown is relative and ae reads no instant from it.
const AGY_LIMIT: &[&str] = &["Individual quota reached"];

/// How a tool draws one of its OWN rows — its usage-limit notice or its
/// transient error. The row starts with `lead` exactly. After the lead and
/// its blanks its text starts with one of `phrases`. [`newest_row`] looks
/// within `window` rows of the last non-blank row. With a Claude box in
/// view, [`claude_error`] checks the last cell above it instead.
/// A transcript quoting the same words is indented under the tool's
/// own furniture, or says something first, so it never matches. A tool without
/// a measured row has no `Banner` for it and books nothing of that class.
struct Banner {
    lead: Lead,
    window: usize,
    phrases: &'static [&'static str],
}

/// How a [`Banner`] row begins, before its text.
enum Lead {
    /// One of these strings at column 0, then any blanks.
    Marks(&'static [&'static str]),
    /// A spinner footer: exactly `indent`, a run of at least one of `glyphs`,
    /// then at least one blank. The spinner animates, so the marker is its
    /// glyph class, never one frame of it.
    Spinner {
        indent: &'static str,
        glyphs: &'static [char],
    },
}

/// Claude 2.1.281 draws the message under its response marker `  ⎿` and
/// NBSP, with up to four dim rows below it; measured chrome puts the row about
/// 8 rows up, and 20 is claude's own prompt window over the same chrome.
const CLAUDE_BANNER: Banner = Banner {
    lead: Lead::Marks(&["  ⎿"]),
    window: 20,
    phrases: CLAUDE_LIMIT,
};
/// Codex 0.156.1 draws an error cell with `■` at column 0, measured 7 rows up
/// from its footer; the rest is room for a wrapped cell and a draft.
const CODEX_BANNER: Banner = Banner {
    lead: Lead::Marks(&["■"]),
    window: 16,
    phrases: CODEX_LIMIT,
};
/// Muse 1.2.1 draws its quota banner and its per-turn 429 row with `◆` at
/// column 0, measured 6 to 12 rows up from its status row; the rest is room
/// for a wrapped cell and a draft.
const MUSE_BANNER: Banner = Banner {
    lead: Lead::Marks(&["◆"]),
    window: 16,
    phrases: MUSE_LIMIT,
};
/// `OpenCode` 1.19.3 draws the limit as its footer row, the capture's last
/// non-blank row: three spaces, an eight-cell spinner of `⬝` and `■` that
/// changes every frame, a space and the vendor's words, with its key hint after
/// them. 8 rows is room for a wrapped footer or a toast above the edge; a row
/// further up is not the live footer.
const OPENCODE_BANNER: Banner = Banner {
    lead: Lead::Spinner {
        indent: "   ",
        glyphs: &['⬝', '■'],
    },
    window: 8,
    phrases: OPENCODE_LIMIT,
};
/// Antigravity (`agy`) 1.5.0 draws the limit row at column 0: the `⚠` glyph and
/// an ASCII space (a bare glyph with no blank after it is no row), then the head.
/// The cell is the row (agy's changelog says it wraps its alerts itself, so a
/// narrow pane draws it over 2 or 3 rows, the head on the first), the `Error ID:`
/// row, a blank and the four-row composer, and 12 leaves room for extra blanks and
/// a short draft. The column and the window are not measured on a live frame
/// (only the human's pasted row exists), so a differing frame reads as no row.
const AGY_BANNER: Banner = Banner {
    lead: Lead::Marks(&["⚠ "]),
    window: 12,
    phrases: AGY_LIMIT,
};
/// Claude draws an API error at column 0 with its wrap at column 2.
/// Version 2.1.358 draws `∷` where older versions drew `⏺` or `●`.
const CLAUDE_ERROR: Banner = Banner {
    lead: Lead::Marks(&["⏺", "●", "∷"]),
    window: 20,
    phrases: CLAUDE_TRANSIENT,
};
/// Codex 0.156.1 draws every turn error in the same `■` cell as its limit.
const CODEX_ERROR: Banner = Banner {
    lead: Lead::Marks(&["■"]),
    window: 16,
    phrases: CODEX_TRANSIENT,
};

/// How a tool draws its usage-limit MENU — a dialog drawn INSTEAD of its input
/// box, not a row in its transcript — data only; the one reader is
/// [`limit_menu`]. The dialog sits under a full-width rule drawn in ONE of its
/// `rules` glyphs on its `title` row, one option is the limit's own (`stop`,
/// read across the option's own wrapped rows), one option row starts with the
/// `selected` glyph, and the `hint` row, read without ASCII case, is the
/// capture's last non-blank row. The other options are the account's
/// (credits, an upgrade) and are neither required nor matched. A tool without
/// a measured menu has no `Menu` and books nothing of this shape.
struct Menu {
    title: &'static str,
    stop: &'static str,
    selected: char,
    hint: &'static str,
    /// The glyphs one rule may be drawn in, one glyph per rule.
    rules: &'static [char],
    /// Rows up from the last non-blank row the whole dialog must sit inside.
    window: usize,
    /// Whether a row above the dialog's rule draws a running turn.
    turn: fn(&str) -> bool,
}

/// Claude's `/rate-limit-options` dialog, measured on a live seat at its
/// weekly limit (`tests/fixtures/claude-limit-menu/`): the box is replaced by
/// a rule, the title, three numbered options and the hint, eight rows at 39
/// columns and one fewer where option 2 does not wrap; 16 leaves room for a
/// narrower wrap and the rows above. Claude Code 2.1.353 (2026-12-21) draws the
/// rule in `▔`, a blank row under the title, option 1 wrapped at 39 columns and
/// the hint in lower case: 14 rows with its notice, inside the same window.
const CLAUDE_LIMIT_MENU: Menu = Menu {
    title: "What do you want to do?",
    stop: "Stop and wait for limit to reset",
    selected: '❯',
    hint: "Enter to confirm · Esc to cancel",
    rules: &['─', '▔'],
    window: 16,
    turn: crate::harness_state::claude_spinner,
};

/// How a tool asks what to do with a resumed conversation another account
/// started — data only; the one reader is [`account_prompt`], which NAMES a live
/// block conservatively, and [`account_form`], which proves the whole measured
/// form an allow-listed move may answer. The title (one of `titles`) sits under
/// a full-width rule of ONE of its `rules` glyphs, and the `hint`, read without
/// ASCII case, is the capture's last non-blank row but for the title rule of a
/// titled conversation ([`hint_last`]).
struct AccountPrompt {
    /// The account form's title, then the organization form's.
    titles: &'static [&'static str],
    rules: &'static [char],
    selected: char,
    /// The measured option heads in order; the last one is the copy.
    options: &'static [&'static str],
    /// How the measured copy option's text ends.
    copy_tail: &'static str,
    hint: &'static str,
    /// The measured indent of every row of the block but the options' text.
    indent: &'static str,
    /// The measured account rows' labels, each with its padding.
    started: &'static str,
    logged: &'static str,
    /// The measured `Started as` cell of the account form: the source is
    /// never named.
    source: &'static str,
    /// The organization form's fourth option, the lasting "don't ask again"
    /// choice: its text before the `Started as` address, and the arrow before
    /// the `Logged in as` cell.
    never: &'static str,
    arrow: &'static str,
    /// Rows up from the last non-blank row the whole prompt must sit inside.
    window: usize,
    /// The second question a copy draws (2.1.358): its title before the
    /// login cell, the measured paragraphs joined with one space per row,
    /// its two options with the second selected first, and its hint.
    confirm: &'static str,
    confirm_paragraphs: &'static [&'static str],
    confirm_options: [&'static str; 2],
    confirm_hint: &'static str,
}

/// Claude Code's prompt on a conversation carried to another account, measured
/// on 2.1.353 (80 columns, 2026-12-21: a `▔` rule) and 2.1.354 (2026-12-22:
/// a Max login draws `▔`, a Team login `─` and names its organization):
/// the title, the two accounts, three options with `Exit Claude Code` selected,
/// two blank rows and the hint — 13 rows. On 2.1.358 (2026-12-25, 60 to 220
/// columns) the organization form names an address in both cells and adds a
/// fourth option. It breaks the login cell and the last two options between
/// words where the pane ends — 18 rows at 60 columns, 13 from 140 on.
const CLAUDE_ACCOUNT_PROMPT: AccountPrompt = AccountPrompt {
    titles: &[
        "This session belongs to another account",
        "This session belongs to another organization",
    ],
    rules: &['▔', '─'],
    selected: '❯',
    options: &["Exit Claude Code", "Change login", "Copy to "],
    copy_tail: " and continue",
    hint: "enter to confirm · esc to exit",
    indent: "  ",
    started: "Started as    ",
    source: "another account",
    logged: "Logged in as  ",
    never: "Continue, and don't ask again for ",
    arrow: " →",
    confirm: "Copy this session to ",
    confirm_paragraphs: &[
        "Continuing this conversation in a new account shares its history, including the files that Claude read, with that account.",
        "Continuing this conversation in a new account shares its history, including the files that Claude read, with that account. Its organization's admins may be able to read it.",
    ],
    confirm_options: ["Continue", "Go Back"],
    confirm_hint: "enter to confirm · esc to cancel",
    window: 20,
};

/// The widest a notice is quoted in a journal summary or a Notify line.
const NOTICE_CELLS: usize = 160;

pub(crate) mod blocked;
pub(crate) mod limit_reset;
pub use limit_reset::{LIMIT_RESET_ACTION, LimitSpan, SeatReset, limit_reset_of, reset_words};
pub mod login;
pub mod quietbound;
pub mod reach;
pub mod schedwake;
pub(crate) mod startup;

/// These notices resolve the current recipient anew on each cycle.
pub(crate) fn owed_notice(action: &str) -> bool {
    matches!(
        action,
        "dead-notice" | "brief-notice" | "instructions-notice" | "direct-loss-notice"
    )
}

/// Quota messages also stay due, but only on the originally booked seat.
pub(crate) fn owed_action(action: &str) -> bool {
    let quota = matches!(action, "quota-advisory" | "quota-checkpoint");
    owed_notice(action) || quota || action == "limit-waiting"
}

/// A slim notice has a three-attempt budget. Like the owed actions it
/// can spend another attempt when the helper could not address the seat.
pub(crate) fn retryable_target(action: &str) -> bool {
    owed_action(action) || action == "slim-notice"
}

/// A refusal loses the action but keeps a notice's reference. An idle
/// nudge has no reference. Challenges, target changes and wake turns
/// carry one too, but the final clause still identifies those turns.
pub(crate) fn refused_notice(row: &Event) -> bool {
    if row.action != crate::tracked::ABANDONED_ACTION
        || row.actor != WATCHDOG_ACTOR
        || row.reference.as_deref().is_none_or(str::is_empty)
    {
        return false;
    }
    let summary = row.summary.as_deref().unwrap_or_default();
    let clause = summary.rsplit("; ").next().unwrap_or_default();
    challenge_named(summary).is_none()
        && crate::wait_on::Class::of_summary(clause).is_none()
        && !clause.ends_with(" continuation turn")
        && !clause.ends_with(" wake turn")
}

/// A held paste or an uncertain result ends the booking just like a delivery.
/// A later entry into the band can reuse the receipt and owe a fresh refusal.
fn quota_settled(row: &Event, action: &str) -> bool {
    if !QUOTA_DELIVERY_ACTIONS.contains(&action) {
        return false;
    }
    crate::tracked::reserved_action(row).0 == action
        || row.action.strip_suffix("-dropped") == Some(action)
            && row
                .summary
                .as_deref()
                .is_some_and(|text| text.starts_with("delivery result uncertain"))
}

/// The first refusal survives a daemon restart. If a viewer held the first
/// attempt, one new observation may still prove the composer occupied.
pub(crate) fn refusal_recorded(
    rows: &[Event],
    action: &str,
    target: &str,
    reference: &str,
    qualifies: impl Fn(&Event) -> bool,
) -> bool {
    for row in rows.iter().rev() {
        // A dead notice reuses the worker's name. Its own next journal
        // entry starts a fresh refusal history, as does a new launch.
        if action == "dead-notice" {
            let own = row.actor == reference && !crate::config::is_reserved_actor(reference);
            let restarted = row.target.as_deref() == Some(reference)
                && (matches!(
                    row.action.as_str(),
                    "dead-cleared" | "pane-back" | "spawn" | "reseat"
                ) || crate::conversation::decode(row).is_some());
            if own || restarted {
                break;
            }
        }
        if row.actor == WATCHDOG_ACTOR
            && row.reference.as_deref() == Some(reference)
            && row.target.as_deref() == Some(target)
        {
            if quota_settled(row, action) {
                break;
            }
            if row.action == crate::tracked::ABANDONED_ACTION && qualifies(row) {
                return true;
            }
        }
    }
    false
}

pub use reach::{
    REACH_COUNTED, REACH_THRESHOLD, REACH_WINDOW_SECS, ReachCut, ReachRefusal, reach_cut,
    reach_due, reach_head, reach_landing, reach_refusals, reach_stand, reach_summary,
};

/// The accepted `quiet_until` deadline of a `working` state declaration
/// (`state working --until`), or `None` for every other record: the predicate
/// [`quietbound::quiet_bound`] folds. The reader already refused a missing,
/// repeated, malformed, past or over-cap value.
#[must_use]
pub(crate) fn accepted_bound(event: &Event) -> Option<crate::time::Timestamp> {
    (event.action == "state" && event.reference.as_deref() == Some("working"))
        .then_some(event.quiet_until)
        .flatten()
}

/// The human decision holding a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    /// The harness asks whether to trust the workspace and its settings.
    FolderTrust,
    /// The harness awaits sign-in or browser approval.
    Login,
    /// The harness shows a measured information panel.
    InformationPanel,
    /// The harness asks what to do with a conversation another account
    /// started: exit, change login or copy it over.
    AccountSession,
    /// The harness offers a saved summary instead of the full conversation.
    ResumeQuestion,
    /// The harness offers a new default compaction threshold.
    Autocompact,
    /// The harness asks to run without permission checks.
    BypassPermissions,
    /// The project wants to read instructions outside the working folder.
    ExternalImports,
    /// A tool action needs the person's permission.
    Permission,
    /// The model asks the person to choose or type an answer.
    ModelQuestion,
}

impl DialogKind {
    /// Short name for a launch, delivery or watchdog notice.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FolderTrust => "folder trust",
            Self::Login => "login",
            Self::InformationPanel => "information panel",
            Self::AccountSession => "account session",
            Self::ResumeQuestion => "waits at the resume question of Claude Code",
            Self::Permission => "permission request",
            Self::ModelQuestion => "model question",
            Self::Autocompact => "Claude Code's Autocompact question",
            Self::BypassPermissions => "Bypass Permissions consent",
            Self::ExternalImports => "Claude Code's question about CLAUDE.md imports",
        }
    }

    /// The action the operator can take at the named seat. The account-consent
    /// action leads with [`CONSENT_STOP`], the words every overview shows.
    #[must_use]
    pub const fn action(self) -> &'static str {
        match self {
            Self::FolderTrust
            | Self::Permission
            | Self::ModelQuestion
            | Self::BypassPermissions => "attach to review and answer",
            Self::Login => "attach to complete sign-in",
            Self::InformationPanel => "attach to review the panel",
            Self::ResumeQuestion => "Esc keeps the full conversation",
            Self::Autocompact => "Enter to confirm your choice or Esc to close",
            Self::ExternalImports => {
                "answer it in the pane, or start the worker in the root folder of the checkout"
            }
            Self::AccountSession => {
                "stopped at the account-consent dialog: attach to answer it in the pane, or undo \
                 the move"
            }
        }
    }
}

/// The keys of a question that a seat's module holds: ae draws no key of the dialog.
const HELD_ASK_KEYS: &str = "your choice in its pane";

/// A prompt only the HUMAN may answer, and what it takes to answer it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanPrompt {
    /// The human decision the screen requires.
    pub kind: DialogKind,
    /// The vendor's warning paragraphs, joined and bounded for reporting.
    pub warnings: Vec<String>,
    /// The question row, trimmed — WHAT is being asked.
    pub question: String,
    /// The key-hint row, trimmed — WHAT the human must press. This is the whole
    /// point of naming the prompt: a seat nobody can act on is not news.
    pub keys: String,
    /// The tool's MEASURED folder-trust block, when this prompt is one, whole.
    pub trust: Option<TrustSighting>,
    /// Whether this is a measured information panel whose body is listed
    /// whole, so `auto_trust` may close it with one Escape.
    pub dismiss: bool,
    /// Why a prompt with the tool's folder-trust shape is not its measured
    /// block, in plain words, quoting the measured version: the reason the
    /// naming gives the human. `None` for a measured block or another prompt.
    pub differs: Option<String>,
}

impl HumanPrompt {
    /// A wrap can cost the folder proof even when the question still matches
    /// the measured wording and hint. This comparison never authorizes input.
    pub(crate) fn episode_question(&self) -> &str {
        use crate::tool::Question;

        let row = self.question.as_str();
        if self.kind != DialogKind::FolderTrust {
            return row;
        }
        for (question, block) in crate::tool::trust_questions() {
            if block.hints.contains(&self.keys.as_str())
                && let Some(line) = block.paragraphs.first()
                && let Some(full) = line.split_inclusive('?').next()
                && full.ends_with('?')
            {
                let drawn = match question {
                    Question::StartsWith(head) => row.starts_with(head) && full.starts_with(row),
                    Question::EndsWith(end) => row.ends_with(end) && full.ends_with(row),
                };
                if drawn {
                    return full;
                }
            }
        }
        row
    }

    /// A question that the module of a Claude seat holds open and that ae reads no dialog of:
    /// fixed words of its kind, never text of the dialog.
    pub(crate) fn held_ask(class: crate::hookstate::Class) -> Self {
        let (kind, question) = match class {
            crate::hookstate::Class::Permission | crate::hookstate::Class::Bypass => {
                (DialogKind::Permission, "Claude asks for permission")
            }
            _ => (DialogKind::ModelQuestion, "Claude asks a question"),
        };
        Self {
            kind,
            warnings: Vec::new(),
            question: question.to_owned(),
            keys: HELD_ASK_KEYS.to_owned(),
            trust: None,
            dismiss: false,
            differs: None,
        }
    }

    /// The common operator detail for a startup dialog. Existing
    /// information panels keep their own question-and-keys copy.
    pub(crate) fn startup_notice(&self) -> Option<String> {
        if self.kind == DialogKind::InformationPanel || self.keys == HELD_ASK_KEYS {
            return None;
        }
        let mut detail = match &self.differs {
            Some(why) => format!(
                "{}: {why}; attach to answer it in the pane",
                self.kind.label()
            ),
            None => format!("{} — {}", self.kind.label(), self.kind.action()),
        };
        for warning in &self.warnings {
            detail.push_str(" — ");
            detail.push_str(warning);
        }
        Some(detail)
    }
}

/// Which measured shape of a folder-trust block was drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustVariant {
    /// The block for any folder that is not the user's home folder.
    Plain,
    /// The home-folder block with no settings rows: what a default config
    /// home draws, because the home folder's settings are its user settings.
    Home,
    /// The block with measured settings warnings (permissions, hooks) whose
    /// source row names `.claude/settings.json` alone.
    Settings,
    /// The home-folder block with such settings warnings.
    HomeSettings,
    /// Trust applies to the main checkout, shown separately from the worker.
    Repository,
}

/// What a measured folder-trust block shows. Reading it sends nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustSighting {
    /// The folder the block names, an absolute path: its one row, trimmed,
    /// exactly as drawn, or the rows claude wrapped it over, joined. Empty
    /// exactly when the block draws no folder row ([`TrustSighting::folderless`]).
    pub folder: String,
    /// `None` for a folder drawn on one row. A joined folder proves nothing by
    /// itself, because claude drops a space at a wrap point: this then holds
    /// the refusal it is named with unless the tool provably stands in it.
    pub wrapped: Option<String>,
    /// The arrow that moves the selection onto trust-yes; `None` when trust-yes
    /// is already selected.
    pub toward_yes: Option<crate::tmux::Key>,
    /// Which measured shape was drawn.
    pub variant: TrustVariant,
    /// The raw warnings for settings, or the project path on its own line
    /// followed by the repository layout. Empty for plain and home blocks.
    /// Two reads and the read after the arrow must carry the same text.
    pub block: String,
}

impl TrustSighting {
    /// The block draws no folder row: its heading stands directly above its
    /// question, so the frame names no folder at all. claude 2.1.337 loses one
    /// row of the home folder's hooks block when its window gets shorter after
    /// the first draw, and in a 39x23 pane that row is the folder row. Only the
    /// compact home block with its measured hooks rows is read this way
    /// ([`TrustSighting::variant`] is then `HomeSettings`), and it proves
    /// nothing about the folder by itself: `auto_trust` answers it only for a
    /// seat whose recorded folder is the user's HOME with the tool standing in
    /// it.
    #[must_use]
    pub fn folderless(&self) -> bool {
        self.folder.is_empty()
    }
}

/// Whether `buf` shows a prompt only the HUMAN may answer, for `agent_bin` —
/// the ONE detector, pure, and it NEVER sends a key.
///
/// The gate is an exact binary name, like [`throttle_class`], looked up in the
/// adapter table: a tool's row names its prompt (`tool::PromptSpec`)
/// and start dialogs and its composer, so a second tool is a second ROW, never a second branch
/// here. A renamed binary, or a tool with
/// no prompt measured, reads as no prompt, which degrades SAFE (no notify, and
/// readiness still refuses what it cannot prove). Grok's folder question and
/// its two choices can sit anywhere on the screen. A drawn input row marks
/// a quote, even with a draft. Only a person can answer, even with `auto_trust` on.
///
/// During a turn, a heading on a rail counts only below the last input box.
/// A key hint belongs on the last row, or just above the status for a picker.
/// All three tools draw these questions in place of the input box.
///
/// For option menus the window is a fixed count of ROWS up from the last non-blank
/// row, not a trailing run of non-blank rows: a modal carries blank rows between
/// its parts, and agy's ends on a status line, so a run degenerates to that one
/// line. Height-independent, it
/// covers a fresh-pane modal and a mid-session one the same way. Everything
/// must hold together inside it: a question row, a selected option row with
/// at least one sibling, a key-hint row after them, the row's title under its
/// rule where it names one, and NO composer — that last read by the
/// composer's own owner rather than a second copy of its fence, so the two
/// cannot drift apart.
#[must_use]
pub fn human_prompt_class(buf: &str, agent_bin: &str) -> Option<HumanPrompt> {
    let adapter = crate::tool::ToolKind::from_known_binary_name(agent_bin)?.adapter();
    let main = (adapter.input.model == crate::tool::InputModel::StyleDelimited)
        .then(|| crate::harness_state::main_thread(buf));
    let buf = main.as_deref().unwrap_or(buf);
    turn_prompt(buf, adapter)
        .or_else(|| startup::read(buf, adapter))
        .or_else(|| resume_prompt(buf, adapter))
        .or_else(|| legacy_prompt(buf, adapter))
        .or_else(|| account_prompt(buf, agent_bin))
        .or_else(|| confirm_prompt(buf, agent_bin))
}

/// The observation the answer sequence reads, including its post-key clear
/// check. It is [`human_prompt_class`] itself, so the watchdog's sighting and
/// the answer's reads carry the same variant and `block` for one frame, and a
/// block that is still up never reads as clear.
pub(crate) fn answer_prompt(buf: &str, agent_bin: &str) -> Option<HumanPrompt> {
    human_prompt_class(buf, agent_bin)
}

/// The two paragraphs under the title can both wrap in a narrow pane.
fn picker_question(
    buf: &str,
    title: &str,
    prefix: &str,
    hint: &str,
    status: &str,
) -> Option<String> {
    let window = bottom_window(buf, 40)?;
    let [body @ .., keys, footer] = window.as_slice() else {
        return None;
    };
    if keys.trim() != hint || !footer.trim().starts_with(status) {
        return None;
    }
    let mut groups = body
        .rsplit(|row| row.trim().is_empty())
        .filter(|group| !group.is_empty());
    let options = groups.next()?;
    let ask = startup::joined(groups.next()?);
    let [heading, rule] = groups.next()? else {
        return None;
    };
    let mut choices = options
        .iter()
        .map(|row| row.trim())
        .filter(|row| numbered(row, '>'));
    if heading.trim() != title
        || !rule_covers(rule, &[hint], |row| row.chars().count())
        || choices.clone().count() < 2
        || !choices.any(|row| row.starts_with('>'))
    {
        return None;
    }
    let text = ask.strip_prefix(prefix)?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Read from the bottom so that a quote above a live question cannot hide
/// it, and a quote above the composer cannot hold delivery. Focus, feedback
/// and selection changes keep the same name for the watchdog episode.
fn turn_prompt(buf: &str, adapter: &crate::tool::ToolAdapter) -> Option<HumanPrompt> {
    use crate::tool::TurnDialog;
    use DialogKind::{ModelQuestion, Permission};

    let mut rows = buf.trim_end().lines().rev().map(str::trim);
    let mut picker = None;
    let kind = match adapter.kind.turn_dialog()? {
        TurnDialog::Picker {
            title,
            prefix,
            hint,
            status,
        } => {
            picker = Some((picker_question(buf, title, prefix, hint, status)?, hint));
            ModelQuestion
        }
        TurnDialog::Heading {
            rail,
            box_end,
            permission,
            question,
        } => loop {
            let row = rows.next()?;
            if row.starts_with(box_end) {
                return None;
            }
            if !row.starts_with(rail) {
                continue;
            }
            let heading = row.trim_start_matches(rail).trim_start();
            if permission.iter().any(|title| heading.starts_with(title)) {
                break Permission;
            }
            // A wide pane can draw the sidebar on the same row.
            if heading == question
                || heading
                    .strip_prefix(question)
                    .is_some_and(|tail| tail.starts_with("    "))
            {
                break ModelQuestion;
            }
        },
        TurnDialog::Footer {
            select,
            permission,
            question,
            save,
            input_edges,
            feedback,
            answer,
            back,
        } => {
            let mut hints = rows.next()?.split('│').map(str::trim);
            let first = hints.next()?;
            let digits =
                |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            let numbered = first
                .strip_suffix(select)
                .and_then(|count| count.split_once('/'))
                .is_some_and(|(at, total)| digits(at) && digits(total));
            let second = hints.next();
            // Editing a queued message has the same save hint as editing a
            // permission pattern. Only the queued message has an input box.
            let pattern = first == save[0]
                && second == Some(save[1])
                && !rows
                    .find(|row| !row.is_empty())
                    .is_some_and(|row| row.starts_with(input_edges));
            if numbered
                || first == permission
                || pattern
                || (first == feedback && second == Some(back))
            {
                Permission
            } else if question.contains(&first) || (first == answer && second == Some(back)) {
                ModelQuestion
            } else {
                return None;
            }
        }
    };
    let (question, keys) = picker.unwrap_or_else(|| {
        let ask = if kind == Permission {
            "Allow this action?"
        } else {
            "Which answer should the model use?"
        };
        (
            ask.to_owned(),
            "Enter only after checking the selected option or text",
        )
    });
    Some(HumanPrompt {
        kind,
        warnings: Vec::new(),
        question,
        keys: keys.to_owned(),
        trust: None,
        dismiss: false,
        differs: None,
    })
}

/// Whether a Codex frame shows an open approval dialog: the command, patch and MCP tool shapes of
/// Codex 0.180.0, for the hook state only. Such a dialog is drawn in place of the input box, so
/// its footer must be the last text of the frame: the same words above a drawn box are a quote.
/// Above the footer stands a selected numbered choice, and above that the question. Codex's other
/// dialogs are not measured and are no question here.
#[must_use]
pub fn codex_approval(capture: &str) -> bool {
    let mut rows = capture.trim_end().lines().rev().map(str::trim);
    if !approval_footer(&mut rows) {
        return false;
    }
    let (mut chosen, mut block) = (false, String::new());
    for row in rows {
        if row.is_empty() {
            block.clear();
        } else if chosen {
            block = format!("{row} {block}");
            if approval_question(&block) {
                return true;
            }
        } else {
            chosen = row
                .strip_prefix("› ")
                .and_then(|choice| choice.split_once(". "))
                .is_some_and(|(number, _)| number.parse::<u8>().is_ok());
        }
    }
    false
}

/// Take the footer of an approval dialog from the bottom rows, also wrapped by a narrow pane.
fn approval_footer<'a>(rows: &mut impl Iterator<Item = &'a str>) -> bool {
    const FOOTERS: [&str; 2] = [
        "Press enter to confirm or esc to cancel",
        "enter to submit | esc to cancel",
    ];
    let mut tail = String::new();
    rows.by_ref().take(4).any(|row| {
        tail = format!("{row} {tail}");
        FOOTERS.contains(&tail.trim_end())
    })
}

fn approval_question(block: &str) -> bool {
    block.contains("Would you like to run the following command?")
        || block.contains("Would you like to make the following edits?")
        || block
            .split_once("Allow the ")
            .and_then(|(_, rest)| rest.split_once(" MCP server to run tool "))
            .is_some_and(|(_, tool)| tool.contains('?'))
}

fn legacy_prompt(buf: &str, adapter: &crate::tool::ToolAdapter) -> Option<HumanPrompt> {
    if let Some(panel) = adapter
        .panel
        .or_else(|| adapter.kind.theme_picker(buf))
        .and_then(|panel| panel_shown(buf, adapter.input, panel))
    {
        return Some(panel);
    }
    // A whole measured trust block wins over every shape that is only named,
    // whichever layout or question row comes first: a stray question row or
    // an older layout's clipped header above the live block pairs with its
    // hint and selection too, and must not mask it. Otherwise the first
    // complete shape is named.
    let mut named = None;
    for spec in std::iter::successors(adapter.prompt.as_ref(), |spec| spec.also) {
        for found in prompt_shown(buf, adapter.input, spec) {
            if found.trust.is_some() {
                return Some(found);
            }
            named.get_or_insert(found);
        }
    }
    named
}

/// Every complete shape of one measured layout of a tool's prompt, top-down,
/// for [`legacy_prompt`] to choose from.
fn prompt_shown(
    buf: &str,
    input: crate::tool::InputSpec,
    spec: &crate::tool::PromptSpec,
) -> Vec<HumanPrompt> {
    let Some(rows) = startup::prompt_window(buf, spec) else {
        return Vec::new();
    };
    let window = rows.as_slice();
    // A Claude modal can sit below an older box still in this window.
    let composed = has_composer(window, input);
    if composed && input.model != crate::tool::InputModel::BorderDelimited {
        return Vec::new();
    }
    // EVERY question row is tried, top-down, and every COMPLETE shape is kept.
    // A single-shot first match would blind the detector on its own evidence: a
    // transcript row above the modal that merely ENDS in `?`, paired with the
    // real hint row below it, encloses no selected option — and the live modal
    // under it would read as nothing at all. One residual is named rather than
    // fixed: when leaked scrollback inside the window carries its own question,
    // that row can be the one REPORTED, while the latch and the keys stay the
    // modal's.
    window
        .iter()
        .enumerate()
        .filter(|(_, row)| asks(spec.question, row))
        .filter_map(|(question, _)| {
            // The question itself heads a layout without a title.
            let head = match spec.title {
                Some(title) => title_at(window, question, title)?,
                None => question,
            };
            if composed && !box_above(window, head, input) {
                return None;
            }
            let after = &window[question + 1..];
            let keys = after
                .iter()
                .position(|row| spec.keys.iter().any(|key| row.contains(key)))?;
            // The window ends on its last non-blank row, so that row is the
            // hint exactly when nothing follows it in `after`.
            if spec.hint_last && keys + 1 != after.len() {
                return None;
            }
            // TWO option rows at least, and one of them SELECTED: a lone
            // paragraph between a question and a hint is prose, not a choice.
            // The sibling may sit on EITHER side of the selected row — the
            // selection travels with the human's arrow keys, and on the last
            // option there is nothing below it to find.
            let options = &after[..keys];
            let selected = options
                .iter()
                .position(|row| row.trim_start().starts_with(spec.selected))?;
            let sibling = |rows: &[&str]| rows.iter().any(|row| !row.trim().is_empty());
            if !sibling(&options[..selected]) && !sibling(&options[selected + 1..]) {
                return None;
            }
            let block = spec.trust.map(|trust| {
                trust_block(window, question, question + 1 + keys, trust, spec.selected)
                    .map_err(|why| startup::differs(trust.measured, &why))
            });
            let (trust, differs) = match block {
                None => (None, None),
                Some(Ok(sighting)) => (Some(sighting), None),
                Some(Err(why)) => (None, Some(why)),
            };
            Some(HumanPrompt {
                kind: DialogKind::FolderTrust,
                warnings: Vec::new(),
                question: reported(spec.question, window[question]),
                keys: after[keys].trim().to_owned(),
                trust,
                dismiss: false,
                differs,
            })
        })
        .collect()
}

/// The information panel [`human_prompt_class`] names for a tool that measured
/// one: its hint the last non-blank row, its title at most `window` rows up,
/// and no composer drawn there. The rows under the title, wrapped rows joined,
/// must be one listed body WHOLE for it to be dismissable.
fn panel_shown(
    buf: &str,
    input: crate::tool::InputSpec,
    panel: crate::tool::PanelSpec,
) -> Option<HumanPrompt> {
    let rows = bottom_window(buf, panel.window)?;
    let (hint, above) = rows.split_last()?;
    if hint.trim() != panel.hint || has_composer(&rows, input) {
        return None;
    }
    let (open, close) = panel.counted;
    let title = above.iter().map(|row| row.trim()).position(|row| {
        let count = row
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close));
        row == panel.title
            || count
                .and_then(|count| count.split_once(" of "))
                .is_some_and(|(at, of)| match (at.parse::<u16>(), of.parse::<u16>()) {
                    (Ok(at), Ok(of)) => 1 <= at && at <= of,
                    _ => false,
                })
    })?;
    let mut body = String::new();
    for row in above[title + 1..].iter().map(|row| row.trim()) {
        if !row.is_empty() && !body.is_empty() && !body.ends_with('-') {
            body.push(' ');
        }
        body.push_str(row);
    }
    Some(HumanPrompt {
        kind: DialogKind::InformationPanel,
        warnings: Vec::new(),
        question: above[title].trim().to_owned(),
        keys: panel.hint.to_owned(),
        trust: None,
        dismiss: panel
            .bodies
            .iter()
            .any(|whole| fills(&body, whole, panel.slot_bytes)),
        differs: None,
    })
}

/// Whether `body` is `whole` with every `{}` filled by one token of at most
/// `max` bytes, holding no whitespace and no backtick.
fn fills(body: &str, whole: &str, max: usize) -> bool {
    let mut pieces = whole.split("{}");
    let Some(mut rest) = pieces.next().and_then(|first| body.strip_prefix(first)) else {
        return false;
    };
    for piece in pieces {
        let Some(at) = rest.find(piece) else {
            return false;
        };
        let slot = &rest[..at];
        if slot.is_empty()
            || slot.len() > max
            || slot.contains(|ch: char| ch.is_whitespace() || ch == '`')
        {
            return false;
        }
        rest = &rest[at + piece.len()..];
    }
    rest.is_empty()
}

/// The trust block bound to the ONE match [`human_prompt_class`] chose — its
/// question row at `question`, its hint row at `hint` — or, in plain words,
/// why the window does not hold one measured block whole: heading, absolute
/// paths on separate rows or a measured folder wrap, every paragraph of one
/// measured variant, exactly the measured options with one selected, the
/// hint, and no more rows below it than the tool draws. A third option, a
/// reordered pair, an unmeasured row, or a live prompt drawn under a quoted
/// block is a reason, never a sighting.
fn trust_block(
    window: &[&str],
    question: usize,
    hint: usize,
    spec: crate::tool::TrustSpec,
    glyph: char,
) -> Result<TrustSighting, String> {
    use crate::tool::FolderAt;

    let filled = |row: &&&str| !row.trim().is_empty();
    let (folder, wrapped, body) = match spec.folder {
        FolderAt::UnderHeading | FolderAt::Codex { .. } => {
            if let FolderAt::Codex { note, .. } = spec.folder
                && let Some(paths) = startup::codex_paths(&window[..question], spec.heading, note)?
            {
                return paths.sighting(window, hint, spec, glyph);
            }
            let (folder, wrapped) = folder_above(window, question, spec)?;
            (folder, wrapped, question)
        }
        FolderAt::UnderQuestion => folder_below(window, question, hint, spec)?,
        FolderAt::Repository { opened_from } => {
            let paths = startup::claude_paths(window, question, spec.heading, opened_from)?;
            return paths.sighting(window, hint, spec, glyph);
        }
    };
    startup::check_trust_hint(window[hint], spec.hints)?;
    if window[hint + 1..].iter().filter(filled).count() > spec.trailer {
        return Err("rows are drawn below the hint".to_owned());
    }
    let runs: Vec<&[&str]> = window[body..hint]
        .split(|row| row.trim().is_empty())
        .filter(|run| !run.is_empty())
        .collect();
    let (options, paragraphs) = runs.split_last().ok_or("no option rows")?;
    let variant = trust_variant(paragraphs, spec)?;
    let drawn: Vec<(bool, &str)> = options
        .iter()
        .map(|row| match row.trim().strip_prefix(glyph) {
            Some(rest) => (true, rest.trim_start()),
            None => (false, row.trim()),
        })
        .collect();
    let chosen = drawn.iter().filter(|(on, _)| *on).count();
    if chosen != 1
        || drawn
            .iter()
            .map(|(_, text)| *text)
            .ne(spec.options.iter().copied())
    {
        return Err(format!(
            "the options are not exactly \"{}\" with one selected",
            spec.options.join("\" and \"")
        ));
    }
    if spec.compact && paragraphs.len() == 1 {
        let heading = window[..question]
            .iter()
            .rposition(|row| row.trim() == spec.heading)
            .ok_or("no heading row above the question")?;
        // The rule this block is drawn under, not one an earlier heading lends.
        let ruled = heading.checked_sub(1).is_some_and(|rule| {
            rule_covers(window[rule], &window[heading..], |row| row.chars().count())
        });
        if !ruled {
            return Err("the block is not drawn right under its rule".to_owned());
        }
        let block = &window[heading..=hint];
        if let Some(why) = startup::compact_frame(block, question - heading, spec, glyph, false) {
            return Err(why);
        }
    }
    let at = drawn
        .iter()
        .position(|(on, _)| *on)
        .ok_or("no option is selected")?;
    let yes = spec
        .options
        .iter()
        .position(|option| *option == spec.yes)
        .ok_or("the measured options name no trust-yes")?;
    Ok(TrustSighting {
        folder,
        wrapped,
        toward_yes: match yes.cmp(&at) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(crate::tmux::Key::Down),
            std::cmp::Ordering::Less => Some(crate::tmux::Key::Up),
        },
        variant,
        block: String::new(),
    })
}

/// The folder of a block that draws it above the question, under its heading:
/// one absolute row, or one path wrapped as measured, which is named with why.
fn folder_above(
    window: &[&str],
    question: usize,
    spec: crate::tool::TrustSpec,
) -> Result<(String, Option<String>), String> {
    let mut above = window[..question]
        .iter()
        .rev()
        .filter(|row| !row.trim().is_empty());
    let row = above
        .next()
        .ok_or("no folder row above the question")?
        .trim();
    if above.next().map(|row| row.trim()) == Some(spec.heading) {
        if !row.starts_with('/') {
            return Err("the folder row is not an absolute path".to_owned());
        }
        return Ok((row.to_owned(), None));
    }
    if spec.heading == "Folder access" && startup::narrow_folder(window, question, spec.heading) {
        return Err(startup::NARROW_FOLDER.to_owned());
    }
    let split = format!("the folder row is not one row under \"{}\"", spec.heading);
    let Some(folder) = wrapped_block(window, question, spec) else {
        return Err(split);
    };
    Ok((folder, Some(startup::differs(spec.measured, &split))))
}

/// The folder of a block that draws it under its question, which is the
/// block's heading right under its rule, and the row after it, where the
/// paragraphs start. Claude 2.1.358 draws a long path behind a gutter on
/// every row (see `tests/fixtures/claude-trust/README.md`).
fn folder_below(
    window: &[&str],
    question: usize,
    hint: usize,
    spec: crate::tool::TrustSpec,
) -> Result<(String, Option<String>, usize), String> {
    let block = window.get(question..=hint).ok_or("no question or hint")?;
    let rule = question
        .checked_sub(1)
        .and_then(|at| window.get(at))
        .filter(|rule| rule_covers(rule, block, |row| row.chars().count()))
        .ok_or("the block is not drawn right under its rule")?;
    if block.first().map(|row| row.trim()) != Some(spec.heading) {
        return Err(format!("the question row is not \"{}\"", spec.heading));
    }
    let split = "the folder row is not one absolute path on one row";
    let cut = rule.chars().count().checked_sub(4).ok_or(split)?;
    let at = (question + 1..hint)
        .find(|&at| window.get(at).is_some_and(|row| !row.trim().is_empty()))
        .ok_or("no folder row under the question")?;
    let below = window.get(at..hint).ok_or(split)?;
    let end = below
        .iter()
        .position(|row| row.trim().is_empty())
        .ok_or(split)?;
    let rows = below.get(..end).ok_or(split)?;
    let body = at + end;
    if let [row] = rows {
        let path = row.trim();
        if path.starts_with('/') && path.chars().count() <= cut {
            return Ok((path.to_owned(), None, body));
        }
        return Err(split.to_owned());
    }
    // Leave the space after the bar for wrapped_folder to check as its
    // one-cell indent. The gutter and the right margin take four cells.
    let fragments = rows
        .iter()
        .map(|row| row.strip_prefix(" │"))
        .collect::<Option<Vec<_>>>()
        .ok_or(split)?;
    let folder = startup::wrapped_folder(&fragments, cut).ok_or(split)?;
    Ok((folder, Some(startup::differs(spec.measured, split)), body))
}

/// The folder of a block whose rows between its heading and the question at
/// `question` are one path its tool wrapped, in a block drawn right under its
/// rule: the rule is as wide as the frame.
fn wrapped_block(window: &[&str], question: usize, spec: crate::tool::TrustSpec) -> Option<String> {
    let short = spec.wrap?;
    let title = window[..question]
        .iter()
        .rposition(|row| row.trim() == spec.heading)?;
    let rule = *window.get(title.checked_sub(1)?)?;
    if !rule_covers(rule, &window[title..], |row| row.chars().count()) {
        return None;
    }
    let mut runs = window[title + 1..question]
        .split(|row| row.trim().is_empty())
        .filter(|run| !run.is_empty());
    match (runs.next(), runs.next()) {
        (Some(run), None) => startup::wrapped_folder(run, rule.chars().count().checked_sub(short)?),
        _ => None,
    }
}

/// Which measured variant the drawn runs are, or the first paragraph that
/// differs from the closest one. A run is one paragraph, or, in the compact
/// layout of a tool that draws one, every paragraph of the body.
fn trust_variant(runs: &[&[&str]], spec: crate::tool::TrustSpec) -> Result<TrustVariant, String> {
    let plain: Vec<String> = spec.paragraphs.iter().map(|&row| row.to_owned()).collect();
    if let ([rows], true) = (runs, spec.compact) {
        return compact_variant(rows, &plain, spec);
    }
    let drawn: Vec<String> = runs.iter().map(|run| startup::joined(run)).collect();
    let drawn = drawn.as_slice();
    if drawn == plain.as_slice() {
        return Ok(TrustVariant::Plain);
    }
    let Some(home) = spec.home else {
        return Err(startup::first_difference(drawn, &plain, spec.compact));
    };
    // Each sentence starts on its own row in the same run. At 40 columns
    // both wrap (claude-home-trust-longpath-2.1.358-40x30.txt).
    if spec.folder == crate::tool::FolderAt::UnderQuestion {
        if let ([rows], [warning]) = (runs, plain.as_slice())
            && let Some(sentence) = home.access.strip_suffix(warning.as_str())
            && startup::compact_is(rows, &[sentence.trim_end().to_owned(), warning.clone()])
        {
            return Ok(TrustVariant::Home);
        }
        return Err(startup::first_difference(drawn, &plain, false));
    }
    let mut bare = plain.clone();
    let Some(access) = bare.get_mut(home.at) else {
        return Err(startup::first_difference(drawn, &plain, spec.compact));
    };
    home.access.clone_into(access);
    if drawn == bare.as_slice() {
        return Ok(TrustVariant::Home);
    }
    let mut settings = bare.clone();
    if let Some(last) = settings.pop() {
        settings.push(home.hooks.to_owned());
        settings.push(format!("{} {last}", home.loads));
    }
    // The settings reader owns every answerable home settings block, in its
    // measured rows only. The same paragraphs reaching this reader were drawn
    // in another layout, so they are named, never answered.
    if drawn == settings.as_slice() {
        return Err("the home settings rows are not in their measured layout".to_owned());
    }
    let closest = if drawn.get(home.at).map(String::as_str) != Some(home.access) {
        &plain
    } else if drawn.len() > bare.len() {
        &settings
    } else {
        &bare
    };
    Err(startup::first_difference(drawn, closest, spec.compact))
}

/// [`trust_variant`] for a body drawn as one run. The settings reader owns
/// every answerable settings block here too, so those rows are named.
fn compact_variant(
    rows: &[&str],
    plain: &[String],
    spec: crate::tool::TrustSpec,
) -> Result<TrustVariant, String> {
    if startup::compact_is(rows, plain) {
        return Ok(TrustVariant::Plain);
    }
    let drawn = startup::joined(rows);
    let Some(home) = spec.home else {
        return Err(startup::compact_difference(&drawn, &[plain]));
    };
    let mut bare = plain.to_vec();
    let Some(access) = bare.get_mut(home.at) else {
        return Err(startup::compact_difference(&drawn, &[plain]));
    };
    home.access.clone_into(access);
    if startup::compact_is(rows, &bare) {
        return Ok(TrustVariant::Home);
    }
    let mut settings = bare.clone();
    if let Some(last) = settings.pop() {
        settings.extend([home.hooks.to_owned(), home.loads.to_owned(), last]);
    }
    if startup::compact_is(rows, &settings) {
        return Err("the home settings rows are not in their measured layout".to_owned());
    }
    Err(startup::compact_difference(
        &drawn,
        &[plain, &bare, &settings],
    ))
}

/// Whether `row` is the prompt's question row.
fn asks(question: crate::tool::Question, row: &str) -> bool {
    match question {
        crate::tool::Question::EndsWith(end) => row.trim_end().ends_with(end),
        crate::tool::Question::StartsWith(start) => row.trim_start().starts_with(start),
    }
}

/// The question as the human is told it: the whole row, or — for one that
/// runs on past its question — the row through its first `?`, which reads the
/// same at every width that keeps the `?` on the row.
fn reported(question: crate::tool::Question, row: &str) -> String {
    let row = row.trim();
    match question {
        crate::tool::Question::EndsWith(_) => row.to_owned(),
        crate::tool::Question::StartsWith(_) => {
            row.split_inclusive('?').next().unwrap_or(row).to_owned()
        }
    }
}

/// The first `title` row ABOVE the question at `question`, directly under
/// a rule of `─` at least as wide as every row from it to the window's end,
/// the title row included, so a blank row is never that rule —
/// the modal's own frame, which a transcript quoting its prose does not draw.
/// The rows ABOVE the rule do not count: a watchdog capture joins a wrapped
/// launch line into one row wider than the pane.
fn title_at(window: &[&str], question: usize, title: &str) -> Option<usize> {
    (1..question).find(|&at| {
        window[at].trim_start().starts_with(title)
            && rule_covers(window[at - 1], &window[at..], |row| row.chars().count())
    })
}

fn rule_covers(rule: &str, body: &[&str], columns: impl Fn(&str) -> usize) -> bool {
    let width = rule.chars().count();
    rule.chars().all(|ch| ch == '─') && body.iter().all(|row| columns(row) <= width)
}

fn has_composer(rows: &[&str], input: crate::tool::InputSpec) -> bool {
    crate::deliver::region::composer_drawn(&rows.join("\n"), input.model, input.composed)
}

/// Whether the composer in `window` is an older box above the modal that row
/// `head` begins. Claude can overwrite the old lower rule on restart. Only
/// the modal's own rule and the rows it covers can show a live composer.
fn box_above(window: &[&str], head: usize, input: crate::tool::InputSpec) -> bool {
    let Some(rule) = head
        .checked_sub(1)
        .filter(|&at| rule_covers(window[at], &window[head..], |row| row.chars().count()))
    else {
        return false;
    };
    !has_composer(&window[rule..], input)
}

/// The bottom `height` rows of `buf`, ending at its last non-blank row, or
/// `None` for a buffer with no ink — the ONE window cut both pane detectors
/// read ([`human_prompt_class`] and [`limit_notice`]). Measured up from the
/// ink, so it is independent of the pane's height.
fn bottom_window(buf: &str, height: usize) -> Option<Vec<&str>> {
    let rows: Vec<&str> = buf.lines().collect();
    let last = rows.iter().rposition(|row| !row.trim().is_empty())?;
    Some(rows[last.saturating_sub(height.saturating_sub(1))..=last].to_vec())
}

/// Failed print jobs have no pane chrome. Match only a vendor error prefix.
pub(crate) fn headless_limit(binary: &str, notice: &str) -> bool {
    banner_for(binary).is_some_and(|banner| {
        banner
            .phrases
            .iter()
            .any(|phrase| notice.starts_with(phrase))
    })
}

/// The measured notice row of the tool whose binary is `agent_bin`.
fn banner_for(agent_bin: &str) -> Option<&'static Banner> {
    match agent_bin {
        "claude" => Some(&CLAUDE_BANNER),
        "codex" => Some(&CODEX_BANNER),
        "muse" => Some(&MUSE_BANNER),
        "opencode" => Some(&OPENCODE_BANNER),
        "agy" => Some(&AGY_BANNER),
        _ => None,
    }
}

/// The measured error row of the tool whose binary is `agent_bin`.
fn error_row_for(agent_bin: &str) -> Option<&'static Banner> {
    match agent_bin {
        "claude" => Some(&CLAUDE_ERROR),
        "codex" => Some(&CODEX_ERROR),
        _ => None,
    }
}

/// The text after the tool's own marker at the start of a row.
fn after_lead<'a>(lead: &Lead, row: &'a str) -> Option<&'a str> {
    match lead {
        Lead::Marks(marks) => marks
            .iter()
            .find_map(|mark| row.strip_prefix(mark))
            .map(|text| text.trim_start_matches([' ', '\u{a0}'])),
        Lead::Spinner { indent, glyphs } => {
            let run = row.strip_prefix(indent)?;
            let after = run.trim_start_matches(|ch| glyphs.contains(&ch));
            let text = after.trim_start_matches([' ', '\u{a0}']);
            // At least one glyph, and at least one blank before the words.
            (after.len() < run.len() && text.len() < after.len()).then_some(text)
        }
    }
}

fn measured_head(banner: &Banner, text: &str) -> bool {
    banner.phrases.iter().any(|phrase| text.starts_with(phrase))
}

/// The text after the lead when `row` is `banner`'s row.
fn row_text<'a>(banner: &Banner, row: &'a str) -> Option<&'a str> {
    let text = after_lead(&banner.lead, row)?;
    measured_head(banner, text).then_some(text)
}

/// `banner`'s bottom window of `buf`, and the newest row in it that is
/// `banner`'s row, by its index there and its text.
fn newest_row<'a>(buf: &'a str, banner: &Banner) -> Option<(Vec<&'a str>, usize, &'a str)> {
    let window = bottom_window(buf, banner.window)?;
    let (at, text) = window
        .iter()
        .copied()
        .enumerate()
        .rev()
        .find_map(|(at, row)| Some((at, row_text(banner, row)?)))?;
    Some((window, at, text))
}

/// [`limit_notice`] for a journal summary: `·` reads `-` and `’` reads `'`, not the cut's `?`.
#[must_use]
pub fn limit_words(buf: &str, agent_bin: &str) -> Option<String> {
    let drawn = limit_notice(buf, agent_bin)?;
    limit_notice(&buf.replace('·', "-").replace('’', "'"), agent_bin).or(Some(drawn))
}

/// The vendor's OWN usage-limit notice `buf` shows for `agent_bin`, or `None`
/// — the limit half of [`throttle_class`]. The newest notice row inside the
/// bottom window decides, and the notice is that row's text plus the rows its
/// cell continues on up to the first blank or rule row, joined and projected through
/// the one menu-text cutter: the part a human needs is when it resets, and
/// codex wraps that onto the next row. A tool that draws its limit as a MENU
/// instead ([`limit_menu`]) has no such row: its notice is the menu's options,
/// quoted the same way, and a drawn row always outranks it. An ACCOUNT BLOCK
/// (`blocked`: a billing refusal, a spent subscription quota) is the same class
/// under the same latch: it answers only when no usage notice does, and
/// [`blocked::kind_of`] reads its kind back out of the notice.
#[must_use]
pub fn limit_notice(buf: &str, agent_bin: &str) -> Option<String> {
    row_notice(buf, agent_bin)
        .or_else(|| menu_notice(buf, agent_bin))
        .or_else(|| {
            footer_row(buf, agent_bin)
                .map(|row| crate::event_text::display_column(row.trim(), NOTICE_CELLS))
        })
        .or_else(|| blocked::notice(buf, agent_bin))
}

/// The live limit footer row of `buf`, as drawn, when Claude draws it under an
/// empty box with no running turn
/// ([`crate::harness_state::claude_limit_footer_live`]) — the limit a seat
/// shows once its limit dialog was answered — or `None`. The footer alone is
/// no proof: 2.1.317 draws it under work that followed its limit row too. So
/// the newest block above the box must be the answer's own cell
/// ([`answered_above_box`]), and a running turn is refused wherever its row is
/// drawn: a work row under the spinner would hide it from the frame's verdict.
fn footer_row<'a>(buf: &'a str, agent_bin: &str) -> Option<&'a str> {
    // Measured for claude alone, gated by binary like [`menu_for`].
    let tool = crate::tool::ToolKind::from_binary_name(agent_bin);
    if agent_bin != "claude"
        || !crate::harness_state::claude_limit_footer_live(buf, tool)
        || !answered_above_box(buf)
        || crate::harness_state::claude_rest_refused(buf)
        || crate::harness_state::read_frame(buf, tool).is_some_and(|frame| frame.state.is_busy())
        || buf
            .lines()
            .any(|row| crate::harness_state::claude_spinner(row.trim()))
    {
        return None;
    }
    buf.lines().rev().find(|drawn| {
        drawn
            .trim_start()
            .starts_with(crate::harness_state::CLAUDE_LIMIT_FOOTER)
    })
}

/// The head of the cell Claude Code 2.1.353 draws when its limit dialog was
/// answered with a wait (measured 2026-12-21), after the `⎿`.
const CLAUDE_ANSWERED_HEAD: &str = "Claude Code will continue automatically at ";

/// Whether the newest block above the bottom-most bare `❯` box is the answered
/// limit's own cell: past blank rows, only that cell's indented wrap rows, then
/// its `⎿` head. Any other row first — a turn's row, an echo, prose at column 0
/// — is no such cell.
fn answered_above_box(buf: &str) -> bool {
    let rows = crate::harness_state::claude_rows(buf);
    let Some(prompt) = rows
        .iter()
        .rposition(|row| row.trim_matches([' ', '\u{a0}']) == "❯")
    else {
        return false;
    };
    // The row above the prompt is the box's own top rule.
    let above = rows[..prompt.saturating_sub(1)]
        .iter()
        .rev()
        .skip_while(|row| row.trim().is_empty());
    for row in above {
        let text = row.trim_start_matches([' ', '\u{a0}']);
        if let Some(head) = text.strip_prefix('⎿') {
            return head
                .trim_start_matches([' ', '\u{a0}'])
                .starts_with(CLAUDE_ANSWERED_HEAD);
        }
        let wrapped = text.len() < row.len()
            && !text.is_empty()
            && !text.starts_with(CLAUDE_ROW_MARKS)
            && !text.starts_with('❯');
        if !wrapped {
            return false;
        }
    }
    false
}

/// Whether `buf` shows the live limit footer under an empty box with no running
/// turn — the stop proof of a seat whose limit dialog was answered
/// (`reseat::limit_proven`).
#[must_use]
pub fn limit_footer_idle(buf: &str, agent_bin: &str) -> bool {
    footer_row(buf, agent_bin).is_some()
}

/// Whether a newer turn follows the usage-limit row `buf` shows, so the limit it names is over.
/// Doubt answers no: an echo alone, a slash command's `⎿` output or no readable box prove
/// nothing, and a limit footer or menu names the limit of now.
#[must_use]
pub fn limit_superseded(buf: &str, agent_bin: &str) -> bool {
    if footer_row(buf, agent_bin).is_some() || menu_notice(buf, agent_bin).is_some() {
        return false;
    }
    let tool = crate::tool::ToolKind::from_binary_name(agent_bin);
    match agent_bin {
        "claude" => claude_after_limit(buf).is_ok_and(|rows| {
            rows.lines().any(|row| {
                (row.starts_with(['⏺', '●', '∷'])
                    || crate::harness_state::claude_spinner(row.trim()))
                    && !limit_furniture(row.trim(), tool)
            })
        }),
        "codex" => newest_row(buf, &CODEX_BANNER).is_some_and(|(window, at, _)| {
            let mut rows = window[at + 1..].iter();
            let echo = |row: &&str| !row.strip_prefix("› ").map_or("", str::trim).is_empty();
            rows.any(echo) && rows.any(|row| row.starts_with('•'))
        }),
        _ => false,
    }
}

fn row_notice(buf: &str, agent_bin: &str) -> Option<String> {
    let (window, at, text) = newest_row(buf, banner_for(agent_bin)?)?;
    let cell = std::iter::once(text.trim())
        .chain(
            window[at + 1..]
                .iter()
                .map(|row| row.trim())
                .take_while(|row| !row.is_empty() && !row.starts_with(['─', '▔'])),
        )
        .collect::<Vec<_>>()
        .join(" ");
    Some(crate::event_text::display_column(&cell, NOTICE_CELLS))
}

/// A checked continuation after a transient error.
pub const API_RETRY_ACTION: &str = "api-retry";
/// A fresh instruction, never a replay of the interrupted request.
pub const API_RETRY_TEXT: &str = "The last turn ended on a connection error. Check first what is already done, including effects outside ae. Then go on.";

/// The last turn's transient error and whether it followed our repeat turn.
/// A draft holds delivery but does not hide the failure.
#[must_use]
pub fn api_failure(capture: &str, agent_bin: &str) -> Option<(String, bool)> {
    api_tail(capture, agent_bin).map(|(row, tag)| (row, tag.is_some()))
}

/// Judge the newest message head above the composer. Wrapped error bodies
/// can reach column zero and Claude can draw a completion timer after them.
pub(crate) fn failed_turn(buf: &str, bin: &str) -> bool {
    use crate::harness_state::claude_rows;
    let (rows, prompt, heads) = match bin {
        "claude" => (claude_rows(buf), '❯', ['❯', '⏺', '●']),
        "codex" => (buf.lines().collect(), '›', ['›', '•', '■']),
        _ => return false,
    };
    let mut above = rows.into_iter().rev();
    if !above.any(|row| row.starts_with(prompt)) {
        return false;
    }
    let head = above.find(|row| row.starts_with(heads));
    head.is_some_and(|row| {
        row.starts_with("⏺ API Error:")
            || row.starts_with("● API Error:")
            || (row.starts_with('■') && !row.starts_with("■ Conversation interrupted"))
    })
}

/// A tall pane can leave more than 20 blank rows between an error and
/// the box. Only the last cell counts. Its head can wrap before the code.
fn claude_error(buf: &str, rows: &[&str]) -> Option<(usize, String)> {
    let at = rows
        .iter()
        .rposition(|row| !row.starts_with("  ") || row.trim().is_empty())?;
    let head = after_lead(&CLAUDE_ERROR.lead, rows[at])?;
    let cell = error_cell(head, &rows[at + 1..])?;
    if !measured_head(&CLAUDE_ERROR, &cell) || crate::harness_state::running_turn(buf, "claude") {
        return None;
    }
    Some((at, cell))
}

fn window_error(rows: &[&str], banner: &Banner, mark: char) -> Option<(usize, String)> {
    use crate::harness_state::claude_border;
    // Only the error is bounded by the banner window. Work can separate
    // the last user input from that error by many rows.
    let end = rows.iter().rposition(|row| !row.trim().is_empty())?;
    let (at, head) = rows[..=end]
        .iter()
        .enumerate()
        .rev()
        .take(banner.window)
        .find_map(|(at, row)| Some((at, row_text(banner, row)?)))?;
    let prompt = rows.iter().rposition(|row| row.starts_with(mark))?;
    let mut below = rows.get(at + 1..prompt)?;
    if below.last().is_some_and(|row| claude_border(row.trim())) {
        below = &below[..below.len() - 1];
    }
    Some((at, error_cell(head, below)?))
}

/// Join only consecutive wrap rows belonging to the error. A later
/// message, answer or turn timer ends the failure for both readers.
fn error_cell(head: &str, below: &[&str]) -> Option<String> {
    let mut cell = head.trim_end().to_owned();
    let mut ended = false;
    for row in below {
        if row.trim().is_empty() {
            ended = true;
        } else if ended || !row.starts_with("  ") || row.trim().starts_with(CLAUDE_ROW_MARKS) {
            return None;
        } else {
            cell.push(' ');
            cell.push_str(row.trim());
        }
    }
    Some(cell)
}

/// Retain the exact tag for the comparison with the journal reservation.
fn api_tail(buf: &str, bin: &str) -> Option<(String, Option<String>)> {
    use crate::harness_state::{claude_transcript, draft_box, empty_composer_row, running_turn};
    let banner = error_row_for(bin)?;
    let tool = crate::tool::ToolKind::from_binary_name(bin);
    let mark = empty_composer_row(tool)?.chars().next()?;
    let (rows, at, cell) = if mark == '❯' {
        let rows = claude_transcript(buf)?;
        let (at, cell) = claude_error(buf, &rows)?;
        (rows, at, cell)
    } else {
        let rows: Vec<_> = buf.lines().collect();
        let (at, cell) = window_error(&rows, banner, mark)?;
        if running_turn(buf, bin) {
            return None;
        }
        (rows, at, cell)
    };
    if limit_notice(buf, bin).is_some() || !draft_box(buf, tool) {
        return None;
    }
    let tag = rows[..at]
        .iter()
        .rposition(|row| row.starts_with(mark))
        .and_then(|last| {
            let input = rows[last..at].split(|row| row.trim().is_empty()).next()?;
            let echo = joined_echo(input);
            let text = echo.strip_prefix(mark)?.trim_start();
            let body = text
                .strip_prefix(&format!("{} ", nudge_envelope()))
                .unwrap_or(text);
            let tag = body
                .strip_prefix(API_RETRY_TEXT)?
                .strip_prefix(" [")?
                .strip_suffix(']')?;
            let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
            (tag.len() == 12 && tag.bytes().all(hex)).then(|| tag.to_owned())
        });
    Some((cell, tag))
}

/// The last look has no scrollback. Bind it to the error cell alone.
pub(crate) fn api_observation(buf: &str, bin: &str) -> Option<(u64, Option<String>)> {
    let (row, tag) = api_tail(buf, bin)?;
    Some((capture_digest(&row), tag))
}

/// Only Claude's measured echo immediately above the newest limit cell
/// proves a refusal. A later input leaves that proof in the transcript.
pub(crate) fn limit_after_probe(buf: &str, agent_bin: &str) -> bool {
    if agent_bin != "claude" {
        return false;
    }
    let Some((rows, at, _)) = newest_row(buf, &CLAUDE_BANNER) else {
        return false;
    };
    let Some(last) = rows.iter().rposition(|row| {
        row.strip_prefix('❯')
            .is_some_and(|typed| !typed.trim().is_empty())
    }) else {
        return false;
    };
    if last >= at {
        return false;
    }
    let echo = joined_echo(&rows[last..at]);
    let text = echo.trim_start_matches('❯').trim_start();
    text == LIMIT_PROBE_TEXT || text == format!("{} {LIMIT_PROBE_TEXT}", nudge_envelope())
}

fn joined_echo(rows: &[&str]) -> String {
    rows.iter()
        .flat_map(|row| row.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The drawn rows of the cell [`limit_notice`] reads — the notice row and its
/// continuation up to the first blank row, or a limit menu's title and option
/// rows — or `None` when it reads none.
#[must_use]
pub fn limit_rows<'a>(buf: &'a str, agent_bin: &str) -> Option<Vec<&'a str>> {
    banner_for(agent_bin)
        .and_then(|banner| newest_row(buf, banner))
        .map(|(window, at, _)| {
            window[at..]
                .iter()
                .copied()
                .take_while(|row| !row.trim().is_empty())
                .collect()
        })
        .or_else(|| {
            let dialog = limit_menu(buf, menu_for(agent_bin)?)?;
            Some(dialog.rows[dialog.title..dialog.hint].to_vec())
        })
        .or_else(|| footer_row(buf, agent_bin).map(|row| vec![row]))
        .or_else(|| blocked::rows(buf, agent_bin))
}

/// Whether the limit [`limit_rows`] reads still stands, from what the pane
/// drew after it — the stop proof of a limited claude or muse seat that is not
/// idle-shaped (`reseat::limit_proven`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitStanding {
    /// Only blank rows, user-echo blocks and the vendor's limit furniture follow
    /// the newest limit cell, down to the box (muse: and the box's footer is the
    /// model row alone).
    Stands,
    /// No limit cell of the tool in the scan window: another tool, no limit, a
    /// cell pushed out of view, or (muse) a cell that is no usage-limit stop.
    NoCell,
    /// The cell is in view but no empty prompt box sits below it.
    NoBox,
    /// A row between the cell and the box (muse: or below the box) that could
    /// mean the seat is working. The row, trimmed, one line, at most
    /// [`OFFENDING_ROW_CHARS`] chars.
    RowAfterCell(String),
    /// Muse only: a background task row below the box — the seat still has work
    /// running or watching that a stop would kill. The row, as above.
    BackgroundTask(String),
}

/// The longest offending row a refusal carries, in chars.
const OFFENDING_ROW_CHARS: usize = 80;

/// The glyphs a claude transcript row of its own opens with — the response hook,
/// the assistant and tool bullets and the spinner set. An indented row that
/// starts with one is a row, never a wrapped line of a user echo.
const CLAUDE_ROW_MARKS: [char; 9] = ['⎿', '⏺', '●', '✻', '✽', '✶', '✳', '✢', '·'];

/// The vendor's own limit head, measured at column 0 on 2.1.296 and 2.1.317
/// (`⏺ Usage limit reached[ again] · continuing automatically at … · esc to
/// cancel`): a prefix, because the tail rewords across versions.
const CLAUDE_LIMIT_HEAD: &str = "⏺ Usage limit reached";

/// Whether the limit [`limit_rows`] reads still stands, read from the rows the
/// pane drew between that newest cell and the prompt box below it.
///
/// A limited turn is a user-echo block, the `  ⎿` cell, the vendor's `⏺ Usage
/// limit reached` head and a `✻ … · done` row, in that measured order on
/// 2.1.317. Anything the seat could be working in is a different row, so the
/// region may hold ONLY blank rows, user-echo blocks and that limit furniture:
///
/// - the cell ends at its first blank or non-indented row, so an echo that abuts
///   it is not swallowed into it;
/// - an echo block is a column-0 `❯` with text, then rows that are blank or
///   indented two spaces or more and do not open with a transcript mark glyph;
///   blank rows sit INSIDE an echo (claude keeps the blanks between a pasted
///   body's paragraphs) and never close it, a column-0 row always does;
/// - limit furniture is a column-0 row opening `⏺ Usage limit reached`, the exact
///   cancelled-wait row, or a row the frame grammar reads as finished.
///
/// Every other row is [`LimitStanding::RowAfterCell`]; when unsure, it refuses.
/// Claude, muse ([`muse_limit_standing`]) and agy ([`agy_limit_standing`]) only:
/// no other tool has a measured echo or furniture shape, and each reads only its
/// own grammar.
#[must_use]
pub fn limit_standing(buf: &str, agent_bin: &str) -> LimitStanding {
    match agent_bin {
        "claude" => claude_limit_standing(buf, agent_bin),
        "muse" => muse_limit_standing(buf),
        "agy" => agy_limit_standing(buf),
        _ => LimitStanding::NoCell,
    }
}

/// The row agy draws under its limit row, at column 0: the client's own `Error
/// ID:` row, measured on the human's row beside the client string.
const AGY_ERROR_ID: &str = "Error ID: ";

/// [`limit_standing`] for agy: the newest `⚠ Individual quota reached` row, the
/// `Error ID: ` row directly under it, then ONLY blank rows and exactly the
/// measured empty composer (`deliver::region::composed_ui`, the composer's own
/// owner: rule, an empty `>` row, rule, the `? for shortcuts` footer last).
///
/// The cell ends at the Error ID row, so a work row abutting it is a row after
/// the cell, never part of it. A row under the limit row that is not the Error
/// ID row (a blank, a wrapped tail, work), a draft, a wrapped draft, a missing
/// footer and any other row before the composer refuse. Agy's changelog says it
/// wraps its alerts itself, and a capture joins only the terminal's own soft
/// wraps, so on a pane narrower than the row the second wrapped row is a row
/// after the limit row and refuses. The frame under the limit row is not
/// measured on a live pane; a different one never proves, it falls back to
/// `--stop-unknown`.
fn agy_limit_standing(buf: &str) -> LimitStanding {
    let Some((window, at, _)) = newest_row(buf, &AGY_BANNER) else {
        return LimitStanding::NoCell;
    };
    match window.get(at + 1) {
        Some(row) if row.starts_with(AGY_ERROR_ID) => {}
        Some(row) if !row.trim().is_empty() => {
            return LimitStanding::RowAfterCell(offending_row(row.trim()));
        }
        // A blank or no row under the limit row: the cell has no Error ID row.
        _ => return LimitStanding::NoBox,
    }
    let below: Vec<&str> = window[at + 2..]
        .iter()
        .copied()
        .skip_while(|row| row.trim().is_empty())
        .collect();
    let composed = crate::tool::ToolKind::from_binary_name("agy")
        .adapter()
        .input
        .composed;
    if below.len() == 4 && crate::deliver::region::composed_ui(&below.join("\n"), composed) {
        return LimitStanding::Stands;
    }
    match below.first() {
        // The box is drawn but not proven empty and alone: a draft, a wrapped
        // draft, an unknown footer or closing rule.
        None => LimitStanding::NoBox,
        Some(row) if row.chars().all(|ch| ch == '─') => LimitStanding::NoBox,
        Some(row) => LimitStanding::RowAfterCell(offending_row(row.trim())),
    }
}

/// The rows Claude draws between its newest limit cell and the box below it, or why there are
/// none to judge.
fn claude_after_limit(buf: &str) -> Result<String, LimitStanding> {
    let plain = crate::harness_state::claude_rows(buf).join("\n");
    let Some((window, at, _)) = newest_row(&plain, &CLAUDE_BANNER) else {
        return Err(LimitStanding::NoCell);
    };
    if crate::harness_state::claude_rest_refused(buf) {
        return Err(LimitStanding::NoBox);
    }
    let end = at
        + 1
        + window[at + 1..]
            .iter()
            .take_while(|row| !row.trim().is_empty() && row.starts_with([' ', '\u{a0}']))
            .count();
    // The box: the newest bare prompt row, a rule directly above it, that rule
    // below the cell. A draft or queued text is no bare row.
    let Some(rule) = window
        .iter()
        .rposition(|row| row.trim() == "❯")
        .and_then(|prompt| prompt.checked_sub(1))
        .filter(|&rule| rule >= end && crate::harness_state::claude_border(window[rule].trim()))
    else {
        return Err(LimitStanding::NoBox);
    };
    Ok(window[end..rule].join("\n"))
}

fn claude_limit_standing(buf: &str, agent_bin: &str) -> LimitStanding {
    let tool = crate::tool::ToolKind::from_binary_name(agent_bin);
    let rows = match claude_after_limit(buf) {
        Ok(rows) => rows,
        Err(why) => return why,
    };
    let mut echo = false;
    for row in rows.lines() {
        let text = row.trim().replace('\u{a0}', " ");
        if text.is_empty() {
            continue;
        }
        let indent = row
            .chars()
            .take_while(|ch| matches!(ch, ' ' | '\u{a0}'))
            .count();
        let settled = if indent == 0 {
            echo = text
                .strip_prefix('❯')
                .is_some_and(|typed| !typed.trim().is_empty());
            echo || limit_furniture(&text, tool)
        } else {
            echo && indent >= 2 && !text.starts_with(CLAUDE_ROW_MARKS)
        };
        if !settled {
            return LimitStanding::RowAfterCell(offending_row(&text));
        }
    }
    LimitStanding::Stands
}

/// The words after muse's `◆` on the head of its usage-limit block, measured on
/// `muse-wonder-full-1.0` in two shapes (`Usage limit reached · /upgrade (…) for
/// increased limits, or wait for usage to reset at …` and the bare head): a
/// prefix, because the tail rewords. The per-turn 429 row is the other
/// [`MUSE_LIMIT`] phrase and is no usage-limit stop.
const MUSE_LIMIT_HEAD: &str = "Usage limit reached";

/// The follow-up row that makes the block a STOP, indented two spaces under the head.
const MUSE_LIMIT_STOPPED: &str = "This turn stopped because your usage limit was reached.";

/// The other follow-up rows the block draws, indented under the head: the reset
/// row of the bare head is a prefix (its time varies), the two hints are exact.
const MUSE_LIMIT_RESET: &str = "Your usage resets at ";
const MUSE_LIMIT_HINTS: [&str; 2] = [
    "Check /usage for details.",
    "Send a message to continue when usage is available.",
];

/// The two column-0 rows muse draws between the block and the composer once its
/// quota is nearly spent: the warning (a prefix, its numbers vary) and its tail.
const MUSE_WARNING: &str = "⚠ Usage nearly exhausted";
const MUSE_WARNING_TAIL: &str = "This task may stop before it finishes.";

/// The rule muse draws above its composer, at column 0: the label follows it.
const MUSE_VOICE_RULE: &str = "── Voice input";

/// [`limit_standing`] for muse, read from its measured stop frame: the newest
/// `◆ Usage limit reached` block, then ONLY blank rows and the quota warning,
/// the `── Voice input` rule, an EMPTY `❯` box, its closing rule, and below it
/// the model footer ALONE.
///
/// - the block is the head, the `This turn stopped because your usage limit was
///   reached.` row and its known indented follow-ups ([`MUSE_LIMIT_RESET`],
///   [`MUSE_LIMIT_HINTS`]); the per-turn 429 row, a head without the stop row
///   and a head quoted anywhere but column 0 are no [`LimitStanding::NoCell`] block;
/// - an unknown follow-up, any other row between the block and the box, and any
///   row below the box that is not the footer is [`LimitStanding::RowAfterCell`]:
///   muse echoes a delivered message and draws a working turn as transcript rows,
///   so one is never taken for furniture;
/// - a `└` row below the box is a background task, running, watching or finished:
///   its seat may be watching a thing a stop would kill, so it is
///   [`LimitStanding::BackgroundTask`] whatever it says;
/// - the footer is `model · effort · path · mode` and the window is muse's
///   banner window measured up from the last ink: a block pushed out of it by a
///   long footer region reads as no block.
///
/// When unsure, it refuses.
fn muse_limit_standing(buf: &str) -> LimitStanding {
    match muse_stop(buf) {
        Err(standing) => standing,
        Ok(stop) => muse_footer_standing(&stop.footer),
    }
}

/// A muse stop frame whose block, the rows after it and the box all stand:
/// where its head sits among `buf`'s rows, and the footer region below the
/// box's closing rule, each row trimmed, blank rows dropped.
struct MuseStop<'a> {
    head: usize,
    footer: Vec<&'a str>,
}

/// The walk [`muse_limit_standing`] reads, up to the footer: the stop, or the
/// standing that refused before the footer was reached.
fn muse_stop(buf: &str) -> Result<MuseStop<'_>, LimitStanding> {
    let Some((window, at, text)) = newest_row(buf, &MUSE_BANNER) else {
        return Err(LimitStanding::NoCell);
    };
    let follow = &window[at + 1..];
    let indented = follow
        .iter()
        .take_while(|row| !row.trim().is_empty() && row.starts_with(' '))
        .count();
    let block = &follow[..indented];
    if !muse_limit_head(text) || !block.iter().any(|row| row.trim() == MUSE_LIMIT_STOPPED) {
        return Err(LimitStanding::NoCell);
    }
    if let Some(row) = block.iter().map(|row| row.trim()).find(|row| {
        !(row.starts_with(MUSE_LIMIT_RESET)
            || *row == MUSE_LIMIT_STOPPED
            || MUSE_LIMIT_HINTS.contains(row))
    }) {
        return Err(LimitStanding::RowAfterCell(offending_row(row)));
    }
    let end = at + 1 + indented;
    // The box: the newest bare prompt row, the voice rule directly above it, a
    // rule directly below. A draft, even one that starts on the second line,
    // breaks one of the three.
    let Some(prompt) = window
        .iter()
        .rposition(|row| row.trim() == "❯")
        .filter(|&prompt| {
            prompt > end
                && window.get(prompt + 1).is_some_and(|rule| {
                    crate::harness_state::claude_border(rule.trim())
                        && muse_voice_rule(window[prompt - 1], rule.trim())
                })
        })
    else {
        return Err(LimitStanding::NoBox);
    };
    if let Some(row) = window[end..prompt - 1]
        .iter()
        .map(|row| row.trim_end())
        .find(|row| {
            !(row.trim().is_empty() || row.starts_with(MUSE_WARNING) || *row == MUSE_WARNING_TAIL)
        })
    {
        return Err(LimitStanding::RowAfterCell(offending_row(row.trim())));
    }
    let footer: Vec<&str> = window[prompt + 2..]
        .iter()
        .map(|row| row.trim())
        .filter(|row| !row.is_empty())
        .collect();
    // The window is the suffix of `buf`'s rows that ends at its last ink.
    let start = buf
        .lines()
        .enumerate()
        .filter(|(_, row)| !row.trim().is_empty())
        .last()
        .map_or(0, |(last, _)| (last + 1).saturating_sub(window.len()));
    Ok(MuseStop {
        head: start + at,
        footer,
    })
}

/// [`muse_limit_standing`]'s verdict on the footer region of a stop that
/// stands up to its box.
fn muse_footer_standing(footer: &[&str]) -> LimitStanding {
    if let Some(task) = footer.iter().find(|row| row.starts_with('└')) {
        return LimitStanding::BackgroundTask(offending_row(task));
    }
    if let Some(row) = footer.iter().find(|row| !muse_footer(row)) {
        return LimitStanding::RowAfterCell(offending_row(row));
    }
    match footer {
        [_] => LimitStanding::Stands,
        [] => LimitStanding::NoBox,
        [_, extra, ..] => LimitStanding::RowAfterCell(offending_row(extra)),
    }
}

/// The row muse draws above its task rows, measured on every task frame.
const MUSE_TASK_SELECTOR: &str = "main · ↓ to select";

/// The head of the row muse draws, at column 0, for a model call that failed.
const MUSE_MODEL_FAILED: &str = "◆ model failed: ";

/// The titles of the background tasks a muse stop frame shows when they are
/// the ONLY thing it shows besides the stop, in footer order; `None` otherwise.
///
/// The frame must stand up to its box ([`muse_limit_standing`]'s walk), and its
/// footer must be, in the measured order, an optional [`MUSE_TASK_SELECTOR`],
/// one or more task rows, and the model footer ([`muse_footer`]) last. A task
/// row is `└`, one glyph, a space and the title, cut at its first run of two
/// or more spaces: the status and the elapsed time after it change on their own,
/// and so does the glyph (`◇`, `◈` and `◆` measured on one task), so none of
/// them is the task. Any other row, order or count is no proof.
#[must_use]
pub fn muse_background_tasks(buf: &str) -> Option<Vec<String>> {
    let stop = muse_stop(buf).ok()?;
    let rows = match stop.footer.split_first() {
        Some((first, rest)) if *first == MUSE_TASK_SELECTOR => rest,
        _ => &stop.footer[..],
    };
    let (last, tasks) = rows.split_last()?;
    if tasks.is_empty() || !muse_footer(last) {
        return None;
    }
    tasks
        .iter()
        .map(|row| muse_task_title(row).map(ToOwned::to_owned))
        .collect()
}

/// The title of one trimmed muse task row, or `None` when it is no task row.
fn muse_task_title(row: &str) -> Option<&str> {
    let mut chars = row.strip_prefix("└ ")?.chars();
    if chars.next().is_none_or(char::is_whitespace) {
        return None;
    }
    // One space after the glyph, then the title: a row whose title is blank
    // would otherwise lend its status the title's place.
    let title = chars
        .as_str()
        .strip_prefix(' ')
        .filter(|title| !title.starts_with(char::is_whitespace))?;
    let title = title.split("  ").next().unwrap_or_default().trim_end();
    (!title.is_empty()).then_some(title)
}

/// The reset, in epoch seconds, that the vendor's own 429 row states for the
/// muse stop `buf` draws, or `None` when nothing in `buf` proves one.
///
/// The row is muse's column-0 `◆ model failed: ` row whose block is the
/// nearest block above the newest stop head, joined with its indented
/// continuation rows up to the first blank row, as muse wraps it (measured at
/// 80 columns over three rows): after the head it must be the measured
/// usage-limit sentence, whole ([`crate::quota::muse::limit_reason`]). Between
/// that block and the stop head ONLY blank rows and user-echo blocks may sit —
/// a column-0 `❯ <text>` row and the blank or indented rows after it, the queued
/// message measured there. Anything else (a composer, a footer, a task row, a
/// transcript row, a shell prompt, a banner) may be another incarnation's
/// screen left in the scrollback, so it is no proof. A local time in the stop
/// block (`Nov 9 at 1:00 AM`, `12:11 PM`) names no year or zone and is never read.
#[must_use]
pub fn muse_limit_reset(buf: &str) -> Option<i64> {
    let head = muse_stop(buf).ok()?.head;
    let rows: Vec<&str> = buf.lines().collect();
    let above = rows.get(..head)?;
    let start = above
        .iter()
        .rposition(|row| row.starts_with(MUSE_MODEL_FAILED))?;
    let continued = above[start + 1..]
        .iter()
        .take_while(|row| row.starts_with("  ") && !row.trim().is_empty())
        .count();
    let end = start + 1 + continued;
    let mut echo = false;
    for row in &above[end..] {
        if row.trim().is_empty() {
            continue;
        }
        if row.starts_with([' ', '\u{a0}']) {
            if !echo || !row.starts_with("  ") {
                return None;
            }
            continue;
        }
        echo = row
            .strip_prefix('❯')
            .is_some_and(|typed| typed.starts_with(' ') && !typed.trim().is_empty());
        if !echo {
            return None;
        }
    }
    let sentence = std::iter::once(above[start].trim())
        .chain(above[start + 1..end].iter().map(|row| row.trim()))
        .collect::<Vec<_>>()
        .join(" ");
    crate::quota::muse::limit_reason(
        sentence
            .strip_prefix(MUSE_MODEL_FAILED.trim_end())?
            .trim_start(),
    )
}

/// Whether `text`, the words after the `◆`, is muse's usage-limit head: the
/// phrase and then nothing, or ` · ` and the variable tail (`/upgrade (…) …`),
/// both measured. A word that merely starts with the phrase is not the head.
fn muse_limit_head(text: &str) -> bool {
    text.trim_end()
        .strip_prefix(MUSE_LIMIT_HEAD)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with(" · "))
}

/// Whether `row` is muse's rule above the composer: `── Voice input (` and a
/// hint, then `) `, then `─` out to the SAME width as `closing`, the rule under
/// the box. Measured at 80, 170 and 217 cells on two seats, in both hint
/// spellings; a label alone is no rule.
fn muse_voice_rule(row: &str, closing: &str) -> bool {
    let row = row.trim_end();
    let label = row.trim_end_matches('─');
    label
        .strip_prefix(MUSE_VOICE_RULE)
        .is_some_and(|hint| hint.starts_with(" (") && label.ends_with(") "))
        && row.chars().count() == closing.chars().count()
}

/// The models the fleet's muse profiles run (`--model`), as the composer footer
/// names them (a `-contributor` seat has been measured drawing the base id).
/// Another id is not recognised and refuses.
const MUSE_MODELS: [&str; 6] = [
    "muse-spark-1.3",
    "muse-spark-1.3-contributor",
    "muse-wonder-1.0",
    "muse-wonder-1.0-contributor",
    "muse-wonder-full-1.0",
    "muse-wonder-full-1.0-contributor",
];

/// Whether `row`, trimmed, is muse's composer footer as the fleet's seats draw
/// it: `model · effort · path · mode` with a model of [`MUSE_MODELS`], effort
/// `max` or `xhigh`, a `~` or `/` path, and the `YOLO` mode every profile sets.
/// A model, effort or mode outside what was measured or configured refuses.
fn muse_footer(row: &str) -> bool {
    let fields: Vec<&str> = row.split(" · ").collect();
    let [model, effort, path, mode] = fields.as_slice() else {
        return false;
    };
    MUSE_MODELS.contains(model)
        && matches!(*effort, "max" | "xhigh")
        && path.starts_with(['~', '/'])
        && *mode == "YOLO"
}

/// Whether `text`, a column-0 row, is the vendor's limit furniture rather than
/// work: its head, the cancelled-wait row, or a row that reads as finished.
fn limit_furniture(text: &str, tool: crate::tool::ToolKind) -> bool {
    text.starts_with(CLAUDE_LIMIT_HEAD)
        || tool.limit_wait_cancelled(text)
        || crate::harness_state::claude_done(text)
}

/// `text` as a refusal quotes it: one line, control characters dropped, cut to
/// [`OFFENDING_ROW_CHARS`] chars.
fn offending_row(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(OFFENDING_ROW_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The measured usage-limit menu of the tool whose binary is `agent_bin`.
fn menu_for(agent_bin: &str) -> Option<&'static Menu> {
    match agent_bin {
        "claude" => Some(&CLAUDE_LIMIT_MENU),
        _ => None,
    }
}

/// Whether `tool` draws a measured account-session prompt at all.
pub(crate) fn draws_account_prompt(tool: crate::tool::ToolKind) -> bool {
    account_for(tool.adapter().name).is_some()
}

/// The measured account-session prompt of the tool whose binary is `agent_bin`.
fn account_for(agent_bin: &str) -> Option<&'static AccountPrompt> {
    match agent_bin {
        "claude" => Some(&CLAUDE_ACCOUNT_PROMPT),
        _ => None,
    }
}

/// A live account-session block at the BOTTOM of a capture: the hint the last
/// row ([`hint_last`]), a title of the spec's under the block's own rule. `drawn`
/// holds the non-blank rows between title and hint, untrimmed.
struct AccountBlock<'a> {
    spec: &'static AccountPrompt,
    title: &'a str,
    hint: &'a str,
    drawn: Vec<&'a str>,
    /// Every row from the block's rule to the hint, blank rows included.
    rows: Vec<&'a str>,
}

/// The bottom rows of `buf` up to the hint, and the one row a titled
/// conversation draws directly under it. The caller must prove that row as the
/// title rule of the block it finds; it never counts as a row of the question.
fn hint_last<'a>(
    buf: &'a str,
    spec: &AccountPrompt,
    is_hint: impl Fn(&str) -> bool,
) -> Option<(Vec<&'a str>, Option<&'a str>)> {
    let mut rows = bottom_window(buf, spec.window + 1)?;
    let below = if is_hint(rows.last()?) {
        None
    } else {
        rows.pop()
    };
    let rows = rows.split_off(rows.len().saturating_sub(spec.window));
    is_hint(rows.last()?).then_some((rows, below))
}

fn account_block<'a>(buf: &'a str, agent_bin: &str) -> Option<AccountBlock<'a>> {
    let spec = account_for(agent_bin)?;
    let (rows, below) = hint_last(buf, spec, |row| row.trim().eq_ignore_ascii_case(spec.hint))?;
    let hint = rows.len() - 1;
    let title = (1..hint).find(|&at| {
        spec.titles.contains(&rows[at].trim())
            && menu_rule(rows[at - 1], &rows[at..], spec.rules)
            && below.is_none_or(|row| crate::harness_state::claude_title_rule(row, rows[at - 1]))
    })?;
    Some(AccountBlock {
        spec,
        title: rows[title].trim(),
        hint: rows[hint].trim(),
        drawn: rows[title + 1..hint]
            .iter()
            .copied()
            .filter(|row| !row.trim().is_empty())
            .collect(),
        rows: rows[title - 1..=hint].to_vec(),
    })
}

/// An option row's text without its selection glyph, and whether it had one.
fn account_option(row: &str, selected: char) -> (&str, bool) {
    let row = row.trim();
    row.strip_prefix(selected)
        .map_or((row, false), |text| (text.trim_start(), true))
}

/// The resume question replaces the composer. At 39 columns its title,
/// explanation and first option wrap over 14 rows from rule to hint. The
/// changing age, size and selection do not identify a new question.
fn resume_prompt(buf: &str, adapter: &crate::tool::ToolAdapter) -> Option<HumanPrompt> {
    let spec = adapter.kind.resume_question()?;
    if !buf.trim_end().ends_with(spec.hint) {
        return None;
    }
    let rows = bottom_window(buf, 16)?;
    let (hint, body) = rows.split_last()?;
    let rule = body.iter().rposition(|row| row.starts_with('─'))?;
    if hint.trim() != spec.hint || !menu_rule(rows[rule], &rows[rule + 1..], &['─']) {
        return None;
    }
    let mut groups = body[rule + 1..]
        .split(|row| row.trim().is_empty())
        .filter(|group| !group.is_empty());
    let title = startup::joined(groups.next()?);
    let (age, size) = title
        .strip_prefix("This session is ")?
        .strip_suffix(" tokens.")?
        .split_once(" old and ")?;
    if age.is_empty() || size.is_empty() || startup::joined(groups.next()?) != spec.explanation {
        return None;
    }
    let mut selected = 0;
    let mut options = Vec::new();
    for row in groups.next()? {
        let (text, marked) = account_option(row, spec.selected);
        if marked {
            if !numbered(text, spec.selected) {
                return None;
            }
            selected += 1;
        }
        options.push(text);
    }
    if selected != 1 || groups.next().is_some() || options.join(" ") != spec.options {
        return None;
    }
    Some(HumanPrompt {
        kind: DialogKind::ResumeQuestion,
        warnings: Vec::new(),
        question: "Resume from summary or in full?".to_owned(),
        keys: "Esc".to_owned(),
        trust: None,
        dismiss: false,
        differs: None,
    })
}

/// The account-session prompt the BOTTOM of `buf` draws, as a human prompt to
/// name, or `None`. Conservative, so a live block that drifted from the
/// measured form still holds for the human: the title under the block's own
/// rule, the hint the last row, and the first two measured option heads drawn
/// in order below the title. A prompt scrolled into history, or quoted above
/// another frame, has another last row.
fn account_prompt(buf: &str, agent_bin: &str) -> Option<HumanPrompt> {
    let block = account_block(buf, agent_bin)?;
    let mut heads = block.spec.options.iter().take(2).peekable();
    for row in &block.drawn {
        if heads.peek().is_some_and(|head| {
            account_option(row, block.spec.selected)
                .0
                .starts_with(**head)
        }) {
            heads.next();
        }
    }
    heads.peek().is_none().then(|| HumanPrompt {
        kind: DialogKind::AccountSession,
        warnings: Vec::new(),
        question: block.title.to_owned(),
        keys: block.hint.to_owned(),
        trust: None,
        dismiss: false,
        differs: None,
    })
}

/// What a start that stopped at the account-consent dialog says, in its report,
/// its journal record and the overviews.
pub const CONSENT_STOP: &str = "stopped at the account-consent dialog";

/// The whole measured account-session form, which alone an allow-listed move
/// may answer: which option is selected, which one copies, and the whole block
/// with the selection glyph blanked, so two reads of one form compare equal
/// whatever option they show selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountForm {
    /// The selected option's index in the measured order.
    pub(crate) selected: usize,
    /// The copy option's index: the third option in both forms.
    pub(crate) copy: usize,
    /// Every row from the title to the hint, blank rows included, with the
    /// one selection glyph replaced by a space.
    pub(crate) body: String,
    /// The `Logged in as` cell, which the copy's second question must name
    /// again. Never journaled.
    pub(crate) login: String,
}

/// The measured form the BOTTOM of `buf` draws, or `None`: the block's rule,
/// then row for row the measured layout — one of the two measured titles, a
/// blank row, `Started as` and `Logged in as` with their cells, a blank row,
/// the options in order with exactly one `❯ ` marker and `  ` on the others,
/// the copy option naming the login cell and ending as measured, two blank
/// rows and the hint, every row at its measured indent. The login cell and an
/// option that names it may break between two words, the next row at the
/// text's own column. The account form names no source and draws three options.
/// The organization form names an address in both cells, the login with its
/// parenthesized organization, and draws a fourth option after the copy:
/// "don't ask again" for the `Started as` address, the arrow and the login
/// cell. Any extra, missing, reworded, re-indented or re-selected row, and a
/// break inside a word or in one of the first two options, is `None`.
#[must_use]
pub(crate) fn account_form(buf: &str, agent_bin: &str) -> Option<AccountForm> {
    let block = account_block(buf, agent_bin)?;
    let spec = block.spec;
    // The first title draws the account form, the second the organization form.
    let organization = match spec.titles.iter().position(|title| *title == block.title) {
        Some(0) => false,
        Some(1) => true,
        _ => return None,
    };
    let rows = &block.rows;
    let blank = |row: &str| row.trim().is_empty();
    if at_indent(rows.get(1)?, spec.indent) != Some(block.title) {
        return None;
    }
    let started = at_indent(rows.get(3)?, spec.indent)?.strip_prefix(spec.started)?;
    let mut gap = 4;
    let logged = joined_rows(rows, &mut gap, spec.indent)?;
    // A marker there would be a second selection.
    let logged = logged
        .strip_prefix(spec.logged)
        .filter(|cell| !cell.contains(spec.selected))?;
    if !blank(rows.get(2)?) || !blank(rows.get(gap)?) {
        return None;
    }
    let options = rows.get(gap + 1..)?;
    let cells = if organization {
        logged.split_once(' ').is_some_and(|(login, company)| {
            crate::harness_state::claude_address(started)
                && crate::harness_state::claude_address(login)
                && company
                    .strip_prefix('(')
                    .and_then(|name| name.strip_suffix(')'))
                    .is_some_and(|name| !name.trim().is_empty())
        })
    } else {
        started == spec.source && !logged.is_empty() && !logged.starts_with(' ')
    };
    if !cells {
        return None;
    }
    let copy = spec.options.len() - 1;
    let copy_text = format!("{}{logged}{}", spec.options[copy], spec.copy_tail);
    let never = format!("{}{started}{} {logged}", spec.never, spec.arrow);
    let selected_mark = format!("{} ", spec.selected);
    let mut selected = None;
    let mut at = 0;
    for index in 0..spec.options.len() + usize::from(organization) {
        let row = options.get(at)?.trim_end().strip_prefix(spec.indent)?;
        at += 1;
        let text = if let Some(text) = row.strip_prefix(selected_mark.as_str()) {
            if selected.replace(index).is_some() {
                return None;
            }
            text
        } else {
            row.strip_prefix("  ")?
        };
        let whole = match spec.options.get(index) {
            Some(_) if index == copy => copy_text.as_str(),
            Some(head) => *head,
            None => never.as_str(),
        };
        // Claude breaks an option that names a login between two words, by the
        // pane's width; the next row goes on at the option text's column.
        let mut rest = whole
            .strip_prefix(text)
            .filter(|rest| index >= copy || rest.is_empty())?;
        while !rest.is_empty() {
            let row = options.get(at)?.trim_end().strip_prefix(spec.indent)?;
            rest = rest
                .strip_prefix(' ')?
                .strip_prefix(row.strip_prefix("  ")?)?;
            at += 1;
        }
    }
    // Two blank rows, then the hint, and nothing else.
    match &options[at..] {
        [one, two, hint] if blank(one) && blank(two) => {
            if at_indent(hint, spec.indent) != Some(block.hint) {
                return None;
            }
        }
        _ => return None,
    }
    Some(AccountForm {
        selected: selected?,
        copy,
        body: blanked(rows, spec),
        login: logged.to_owned(),
    })
}

/// The copy's second question, drawn after the Enter on the copy: which of
/// its two options is selected, the login it names and the whole block with
/// the selection glyph blanked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyConfirm {
    /// 0 for `Continue`, 1 for `Go Back`.
    pub(crate) selected: usize,
    /// The login cell the title names. Never journaled.
    pub(crate) login: String,
    pub(crate) body: String,
}

/// The second question's block at the BOTTOM of `buf`: the hint the last row
/// ([`hint_last`]), a title row opening with the question under the block's own
/// full-width rule. Every row from the rule to the hint.
fn confirm_block<'a>(
    buf: &'a str,
    agent_bin: &str,
) -> Option<(&'static AccountPrompt, Vec<&'a str>)> {
    let spec = account_for(agent_bin)?;
    let (rows, below) = hint_last(buf, spec, |row| {
        at_indent(row, spec.indent) == Some(spec.confirm_hint)
    })?;
    let hint = rows.len() - 1;
    let title = (1..hint).find(|&at| {
        at_indent(rows[at], spec.indent).is_some_and(|row| row.starts_with(spec.confirm))
            && menu_rule(rows[at - 1], &rows[at..], spec.rules)
            && below.is_none_or(|row| crate::harness_state::claude_title_rule(row, rows[at - 1]))
    })?;
    Some((spec, rows[title - 1..=hint].to_vec()))
}

/// The second question as a human decision to name, whatever it shows: ae
/// answers it only inside its own copy, and never quotes the login.
fn confirm_prompt(buf: &str, agent_bin: &str) -> Option<HumanPrompt> {
    let (spec, _) = confirm_block(buf, agent_bin)?;
    Some(HumanPrompt {
        kind: DialogKind::AccountSession,
        warnings: Vec::new(),
        question: format!("{}…?", spec.confirm),
        keys: spec.confirm_hint.to_owned(),
        trust: None,
        dismiss: false,
        differs: None,
    })
}

/// The whole measured second question at the BOTTOM of `buf`, or `None`: the
/// rule, the title `Copy this session to <login>?` on one or more rows, a
/// blank row, one of the measured paragraphs on any number of rows (rows
/// joined with one space), a blank row, `Continue` and `Go Back` with exactly
/// one `❯ `, two blank rows and the hint, every row at its measured indent.
#[must_use]
pub(crate) fn copy_confirm(buf: &str, agent_bin: &str) -> Option<CopyConfirm> {
    let (spec, rows) = confirm_block(buf, agent_bin)?;
    let blank = |row: &str| row.trim().is_empty();
    let mut at = 1;
    let heading = joined_rows(&rows, &mut at, spec.indent)?;
    let login = heading.strip_prefix(spec.confirm)?.strip_suffix('?')?;
    if login.is_empty() || login.starts_with(' ') || !blank(rows.get(at)?) {
        return None;
    }
    at += 1;
    let paragraph = joined_rows(&rows, &mut at, spec.indent)?;
    if !spec.confirm_paragraphs.contains(&paragraph.as_str()) || !blank(rows.get(at)?) {
        return None;
    }
    let selected_mark = format!("{} ", spec.selected);
    let mut selected = None;
    for (index, option) in spec.confirm_options.iter().enumerate() {
        let row = rows
            .get(at + 1 + index)?
            .trim_end()
            .strip_prefix(spec.indent)?;
        let text = if let Some(text) = row.strip_prefix(selected_mark.as_str()) {
            if selected.replace(index).is_some() {
                return None;
            }
            text
        } else {
            row.strip_prefix("  ")?
        };
        if text != *option {
            return None;
        }
    }
    match rows.get(at + 3..)? {
        [one, two, _hint] if blank(one) && blank(two) => {}
        _ => return None,
    }
    Some(CopyConfirm {
        selected: selected?,
        login: login.to_owned(),
        body: blanked(&rows, spec),
    })
}

/// The non-blank rows from `at` on, each at exactly `indent`, joined with one
/// space; `at` moves to the first blank row. `None` for no row or one at
/// another indent.
fn joined_rows(rows: &[&str], at: &mut usize, indent: &str) -> Option<String> {
    let mut text = Vec::new();
    while let Some(row) = rows.get(*at).filter(|row| !row.trim().is_empty()) {
        text.push(at_indent(row, indent)?);
        *at += 1;
    }
    (!text.is_empty()).then(|| text.join(" "))
}

/// Every row of a block, joined, with the one selection glyph blanked, so two
/// reads of one block compare equal whatever option they show selected.
fn blanked(rows: &[&str], spec: &AccountPrompt) -> String {
    rows.iter()
        .map(|row| {
            match row
                .trim_end()
                .strip_prefix(spec.indent)
                .and_then(|rest| rest.strip_prefix(spec.selected))
            {
                Some(rest) => format!("{} {rest}", spec.indent),
                None => (*row).to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A form row's text at exactly the measured `indent`, without trailing blanks;
/// `None` for a row drawn at any other indent.
fn at_indent<'r>(row: &'r str, indent: &str) -> Option<&'r str> {
    row.trim_end()
        .strip_prefix(indent)
        .filter(|rest| !rest.starts_with(' '))
}

/// A usage-limit menu as the live bottom of a capture draws it.
struct Dialog<'a> {
    /// The capture's bottom window, ending at the hint row.
    rows: Vec<&'a str>,
    /// The title row's index; the rule is the row above it.
    title: usize,
    /// The hint row's index: the window's last.
    hint: usize,
}

/// The `menu` the BOTTOM of `buf` draws, or `None`. The hint row must be the
/// capture's last non-blank row and the title must sit under the dialog's own
/// full-width rule, as in [`human_prompt_class`], so a transcript quoting the
/// words — indented under the tool's furniture, or above a drawn input box —
/// never matches; between them the limit's own option must be drawn and one
/// option selected. A menu the human dismissed is gone from the capture, and
/// the limit shows as its row again or not at all.
fn limit_menu<'a>(buf: &'a str, menu: &Menu) -> Option<Dialog<'a>> {
    let rows = bottom_window(buf, menu.window)?;
    let hint = rows.len().checked_sub(1)?;
    if !rows[hint].trim().eq_ignore_ascii_case(menu.hint) {
        return None;
    }
    let title = (1..hint).find(|&at| {
        rows[at].trim_start().starts_with(menu.title)
            && menu_rule(rows[at - 1], &rows[at..], menu.rules)
    })?;
    let options = &rows[title + 1..hint];
    let stops = (0..options.len()).any(|at| wrapped_option(options, at, menu));
    let chosen = options.iter().any(|row| {
        row.trim_start().starts_with(menu.selected) && numbered(row.trim(), menu.selected)
    });
    (stops && chosen).then_some(Dialog { rows, title, hint })
}

/// Whether `rule` is the dialog's own rule: one glyph of `glyphs`, the SAME
/// glyph throughout, at least as wide as every row of `body`. The menu's own
/// copy of [`title_at`]'s rule, so the glyphs it adds reach no other prompt.
fn menu_rule(rule: &str, body: &[&str], glyphs: &[char]) -> bool {
    let mut cells = rule.chars();
    let Some(glyph) = cells.next() else {
        return false;
    };
    let width = rule.chars().count();
    glyphs.contains(&glyph)
        && cells.all(|ch| ch == glyph)
        && body.iter().all(|row| row.chars().count() <= width)
}

/// Whether the option at `at` is the menu's stop: a row that opens a numbered
/// option, whose text, joined with the option's own wrapped rows — non-blank
/// rows indented deeper than the option row that open no `N. ` option of
/// their own — starts with `menu.stop`. The join stops once it is as long as
/// the stop, so a later option is never read into it.
fn wrapped_option(options: &[&str], at: usize, menu: &Menu) -> bool {
    let anchor = options[at];
    if !numbered(anchor.trim(), menu.selected) {
        return false;
    }
    let indent = |row: &str| row.len() - row.trim_start().len();
    let mut text = option_text(anchor, menu.selected).to_owned();
    for row in &options[at + 1..] {
        let wrapped = row.trim();
        if text.len() >= menu.stop.len()
            || wrapped.is_empty()
            || indent(row) <= indent(anchor)
            || numbered(wrapped, menu.selected)
        {
            break;
        }
        text.push(' ');
        text.push_str(wrapped);
    }
    text.starts_with(menu.stop)
}

/// Whether a trimmed row opens a numbered option, selected or not.
pub(crate) fn numbered(row: &str, selected: char) -> bool {
    let row = row.strip_prefix(selected).unwrap_or(row).trim_start();
    let rest = row.trim_start_matches(|ch: char| ch.is_ascii_digit());
    rest.len() < row.len() && rest.starts_with(". ")
}

/// An option row's text past its selection glyph and its `N. ` number.
fn option_text(row: &str, selected: char) -> &str {
    let row = row.trim();
    let row = row.strip_prefix(selected).unwrap_or(row).trim_start();
    let numbered = row.trim_start_matches(|ch: char| ch.is_ascii_digit());
    if numbered.len() < row.len() {
        numbered.strip_prefix(". ").unwrap_or(row)
    } else {
        row
    }
}

/// The usage-limit notice a limit MENU is: its options, selection glyph
/// dropped so the quote does not move with the cursor, joined and projected
/// through the one menu-text cutter — the reset time option 2 carries is the
/// part a human needs.
pub(crate) fn menu_notice(buf: &str, agent_bin: &str) -> Option<String> {
    let menu = menu_for(agent_bin)?;
    let dialog = limit_menu(buf, menu)?;
    let cell = dialog.rows[dialog.title + 1..dialog.hint]
        .iter()
        .map(|row| {
            let row = row.trim();
            row.strip_prefix(menu.selected).unwrap_or(row).trim_start()
        })
        .filter(|row| !row.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Some(crate::event_text::display_column(&cell, NOTICE_CELLS))
}

/// Whether `buf` shows the tool's usage-limit MENU with no running turn drawn
/// above it — what a stop may treat as the limit over an empty box, since a
/// dialog replaces the box: nothing a human typed sits in it, and a turn's
/// own row would be the row above the dialog's rule. `false` for a menu with
/// a turn row there, a tool with no measured menu, and every other frame.
#[must_use]
pub fn limit_menu_idle(buf: &str, agent_bin: &str) -> bool {
    let Some(menu) = menu_for(agent_bin) else {
        return false;
    };
    limit_menu(buf, menu).is_some_and(|dialog| {
        !dialog.rows[..dialog.title.saturating_sub(1)]
            .iter()
            .any(|row| (menu.turn)(row.trim()))
    })
}

/// A tool's usage limit ([`limit_notice`]) outlives the cycle and takes
/// priority over its transient error. For Claude with a visible box,
/// [`claude_error`] checks the same last message as the retry. Otherwise
/// [`newest_row`] looks for the tool's own error in its bottom window.
#[must_use]
pub fn throttle_class(buf: &str, agent_bin: &str) -> Option<Throttle> {
    if buf.is_empty() {
        return None;
    }
    if limit_notice(buf, agent_bin).is_some() {
        return Some(Throttle::LimitReached);
    }
    let banner = error_row_for(agent_bin)?;
    if agent_bin == "claude"
        && let Some(above) = crate::harness_state::claude_transcript(buf)
    {
        claude_error(buf, &above)?;
    } else {
        newest_row(buf, banner)?;
    }
    Some(Throttle::Throttled)
}

/// Whether the captured pane buffer shows upstream throttling of EITHER class
/// for the agent whose binary is `agent_bin`.
#[must_use]
pub fn shows_throttle(buf: &str, agent_bin: &str) -> bool {
    throttle_class(buf, agent_bin).is_some()
}

/// Whether an agent is STALE — the composite the watchdog's branches 4, 5 and 6
/// have to ALL decline before branch 7 fires.
#[must_use]
pub fn stale_composite(
    hash_unchanged: bool,
    hash_change_age_secs: u64,
    last_actor_event_age_secs: u64,
    stale_secs: u64,
    is_quiet: bool,
    is_throttled: bool,
) -> bool {
    !is_quiet
        && !is_throttled
        && hash_unchanged
        && hash_change_age_secs >= stale_secs
        && last_actor_event_age_secs >= stale_secs
}

// ---------------------------------------------------------------------------
// Quiet detection — what a quiet state's pane baseline is hashed FROM.

/// The origin envelope the send helper stamps on a watchdog-delivered message
/// — the discriminator that separates a real nudge from an agent QUOTING one,
/// since quoted text renders as prose with no envelope above it. Rendered by
/// the one provenance owner, so the spelling cannot drift from what `send`
/// actually emits.
fn nudge_envelope() -> String {
    crate::provenance::peer(WATCHDOG_ACTOR)
}

/// The nudge's own sentence, for the panes that render it unornamented. The
/// generators spell it through THIS constant, so the delivered bytes and the
/// bytes the footprint filter strips can never drift apart.
pub(crate) const NUDGE_SENTENCE: &str = "Continue working; do not re-plan or ask unless blocked.";
/// The previous sentence. A pane can still carry the nudge the previous core
/// delivered, so the footprint filter strips all three spellings.
pub(crate) const NUDGE_SENTENCE_LEGACY_2: &str =
    "Continue the assigned work now. Do not re-plan or ask unless blocked.";
pub(crate) const NUDGE_SENTENCE_LEGACY: &str = "Status check: if you have more work, continue. \
     Otherwise declare your state so I stop nudging: ";
/// The wait challenge's own opening: it stands where the nudge sentence
/// stands, so the footprint filter strips a wait challenge like a nudge.
pub(crate) const NUDGE_WAIT_OPEN: &str = "Wait check: ";

/// The invitation the nudge ends with, in the current vocabulary.
pub(crate) const NUDGE_TAIL: &str = "/state <waiting-user|waiting-agent|blocked|done> \"<reason>\"";

/// The pre-`waiting-agent` invitation. A pane can still carry the nudge the
/// previous core delivered, so the footprint filter strips BOTH spellings.
const NUDGE_TAIL_LEGACY: &str = "/state <waiting-user|blocked|done> \"<reason>\"";

/// The optional prefix a nudge carries when the session has a goal.
pub(crate) const NUDGE_GOAL_PREFIX: &str = "Session goal: ";

/// The separator between a CLIPPED goal and the nudge sentence: the cutter's
/// trailing mark plus the prefix builder's space, with no added period. The
/// matcher splits on this as well as on `". "`.
const NUDGE_GOAL_CLIPPED_SEP: &str = "… ";

/// The idle reminder's own opening, before the sentence — the spelling
/// `idle_nudge_text` delivers and the one branch the filter must accept.
pub(crate) const NUDGE_IDLE_PREFIX: &str = "You look idle. ";

/// The outstanding-own-work reminder's clause — an opening, an arbitrary
/// reason, a closing — appended AFTER the invitation. Both halves are shared
/// with `idle_nudge_text_waiting`, so the reason stays the only free text.
pub(crate) const NUDGE_WAITING_OPEN: &str = " ae still shows you ";
pub(crate) const NUDGE_WAITING_CLOSE: &str = " — chase them, or declare state.";

/// The state words a `state` echo can name — the alternation in the awk's
/// `is_echo`, and NOT the quiet set: `working` echoes are footprints too. It
/// is the ONE vocabulary ([`crate::state::VALUES`]), so a state the helper
/// accepts can never be a state the echo filter fails to recognize.
const ECHO_STATES: [&str; 5] = crate::state::VALUES;

/// POSIX `[[:space:]]` in the C locale — the class the awk is written against.
const fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

fn trim_start_space(line: &str) -> &str {
    line.trim_start_matches(is_space)
}

fn trim_end_space(line: &str) -> &str {
    line.trim_end_matches(is_space)
}

/// A rendered nudge's HEADER: a submit ornament, then the envelope ALONE.
fn submit_hdr(line: &str) -> bool {
    let body = trim_start_space(trim_end_space(line));
    let mut chars = body.chars();
    if !matches!(chars.next(), Some('›' | '❯')) {
        return false;
    }
    let rest = chars.as_str();
    // `[[:space:]]+` — at least one, then the envelope and nothing else.
    rest.starts_with(is_space) && trim_start_space(rest) == nudge_envelope()
}

/// Two leading whitespace characters — the wrapped body of a rendered block.
fn indented(line: &str) -> bool {
    let mut chars = line.chars();
    matches!(chars.next(), Some(c) if is_space(c)) && matches!(chars.next(), Some(c) if is_space(c))
}

/// The nudge as DELIVERED text, with no origin envelope above it.
fn raw_nudge(line: &str) -> bool {
    let body = trim_end_space(line);
    // The outstanding-own-work reminder appends its own clause AFTER the
    // invitation, and the reason between the clause's two halves is arbitrary:
    // every opening that leaves a plain nudge in front of it is tried, so no
    // reason text can make a delivered reminder read as output.
    let Some(head) = body.strip_suffix(NUDGE_WAITING_CLOSE) else {
        return raw_nudge_plain(body);
    };
    head.match_indices(NUDGE_WAITING_OPEN)
        .any(|(at, _)| raw_nudge_plain(&head[..at]))
}

/// The plain nudge: the invitation ENDS the line, and the body opens with the
/// nudge sentence — directly, behind the idle reminder's own opening, or after
/// a `Session goal: … . ` whose `". "` split the goal branch backtracks over.
fn raw_nudge_plain(body: &str) -> bool {
    let Some(body) = body
        .strip_suffix(NUDGE_TAIL)
        .or_else(|| body.strip_suffix(NUDGE_TAIL_LEGACY))
    else {
        return false;
    };
    if nudge_sentence(body) {
        return true;
    }
    let Some(goal) = body.strip_prefix(NUDGE_GOAL_PREFIX) else {
        return false;
    };
    goal.match_indices(". ")
        .map(|(at, sep)| at + sep.len())
        .chain(
            goal.match_indices(NUDGE_GOAL_CLIPPED_SEP)
                .map(|(at, sep)| at + sep.len()),
        )
        .any(|pos| goal.get(pos..).is_some_and(nudge_sentence))
}

/// The nudge sentence, directly or behind the idle reminder's opening, in all
/// three accepted spellings, or the wait challenge's opening.
fn nudge_sentence(rest: &str) -> bool {
    let rest = rest.strip_prefix(NUDGE_IDLE_PREFIX).unwrap_or(rest);
    [
        NUDGE_SENTENCE,
        NUDGE_SENTENCE_LEGACY_2,
        NUDGE_SENTENCE_LEGACY,
        NUDGE_WAIT_OPEN,
    ]
    .iter()
    .any(|sentence| rest.starts_with(sentence))
}

/// The envelope ALONE on its line — an unmodeled pane's pair form, where the
/// nudge follows on the next line instead of being wrapped under an ornament.
fn raw_env(line: &str) -> bool {
    trim_end_space(line) == nudge_envelope()
}

/// `Marked <agent> <state>` and its optional `:`/`.` remainder — the tail every
/// echo form ends with — or the bounded `Marked <agent> working until HH:MMZ:`.
fn echo_tail(rest: &str) -> bool {
    let Some(sep) = rest.find(' ') else {
        return false;
    };
    if sep == 0 {
        return false; // `[^ ]+` needs at least one character
    }
    let Some(after_agent) = rest.get(sep + 1..) else {
        return false;
    };
    ECHO_STATES.iter().any(|state| {
        after_agent
            .strip_prefix(state)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with([':', '.']))
    }) || after_agent
        .strip_prefix("working until ")
        .and_then(|tail| tail.split_at_checked(6))
        .is_some_and(|(clock, tail)| {
            clock.strip_suffix('Z').is_some_and(is_hhmm) && tail.starts_with(':')
        })
}

/// `HH:MM`, the claude echo's timestamp — `[0-9][0-9]:[0-9][0-9]` exactly.
fn is_hhmm(clock: &str) -> bool {
    let b = clock.as_bytes();
    b.len() == 5
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
}

/// The `state` helper's own echo, in the three CAPTURED renderings.
fn is_echo(line: &str) -> bool {
    // codex:   `  └ Marked <agent> <state>: …`
    let boxed = trim_start_space(line);
    if let Some(after_glyph) = boxed.strip_prefix('└')
        && after_glyph.starts_with(is_space)
        && trim_start_space(after_glyph)
            .strip_prefix("Marked ")
            .is_some_and(echo_tail)
    {
        return true;
    }
    // claude:  `⏺ [HH:MM] Done — output: Marked <agent> <state>: …`
    if let Some(after_open) = line.strip_prefix("⏺ [")
        && let Some((clock, tail)) = after_open.split_at_checked(5)
        && is_hhmm(clock)
        && tail
            .strip_prefix("] Done — output: Marked ")
            .is_some_and(echo_tail)
    {
        return true;
    }
    // Unmodeled pane, no TUI: the bare line.
    line.strip_prefix("Marked ").is_some_and(echo_tail)
}

/// The captured buffer split the way awk splits records: on `\n`, with a final
/// trailing newline being a terminator rather than an empty last record.
fn records(buf: &str) -> impl Iterator<Item = &str> {
    let body = buf.strip_suffix('\n').unwrap_or(buf);
    // `printf '%s' ""` feeds awk zero records, not one empty one.
    let records = if buf.is_empty() { None } else { Some(body) };
    records.into_iter().flat_map(|b| b.split('\n'))
}

/// The pane view with the watchdog's own footprints removed.
#[must_use]
pub fn quiet_filter(buf: &str) -> String {
    let mut out = String::new();
    let mut in_block = false;
    let mut held: Option<&str> = None;
    let mut keep = |line: &str| {
        out.push_str(line);
        out.push('\n');
    };
    for line in records(buf) {
        // Inside a rendered nudge block: swallow its indented body.
        if in_block {
            if indented(line) {
                continue;
            }
            in_block = false;
        }
        // A held raw envelope is only dropped when the raw nudge follows it.
        if let Some(envelope) = held.take() {
            if raw_nudge(line) || quietbound::is_wake_line(line) {
                continue;
            }
            keep(envelope);
        }
        if submit_hdr(line) {
            in_block = true; // rendered, both modeled TUIs
            continue;
        }
        if raw_env(line) {
            held = Some(line); // unmodeled pane: pair form
            continue;
        }
        if raw_nudge(line) || quietbound::is_wake_line(line) || is_echo(line) {
            continue; // unmodeled / legacy watchdog, the quiet wake, and the state echo
        }
        keep(line);
    }
    if let Some(envelope) = held {
        keep(envelope);
    }
    out
}

/// The baseline hash of a pane, over [`quiet_filter`]'s output.
#[must_use]
pub fn quiet_hash(buf: &str) -> u64 {
    fnv1a(quiet_filter(buf).as_bytes())
}

/// The digest of a pane capture as drawn, over every byte of it: unlike
/// [`quiet_hash`] it drops no watchdog footprint, so two captures that differ
/// only in such a line read apart. Two different captures share it only on a
/// 64-bit FNV-1a collision.
#[must_use]
pub fn capture_digest(buf: &str) -> u64 {
    fnv1a(buf.as_bytes())
}

/// FNV-1a 64 over `bytes`.
fn fnv1a(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// The actor every watchdog-originated event carries, and the action its nudge
/// carries.
pub const WATCHDOG_ACTOR: &str = "watchdog";

/// The reference of a local owner line or a receipt for delivery in the orchestrator.
pub(crate) fn told_of(event: &Event) -> Option<&str> {
    if event.actor == WATCHDOG_ACTOR
        && matches!(event.action.as_str(), "chat" | "owner-receipt")
        && event.target.as_deref().is_none_or(str::is_empty)
    {
        event.reference.as_deref()
    } else {
        None
    }
}

/// Passive observations of a lead's input box. They do not advance activity.
pub(crate) const BOX_OCCUPIED: &str = "box-occupied";
pub(crate) const BOX_UNREADABLE: &str = "box-unreadable";
pub(crate) const BOX_FREE: &str = "box-free";
pub(crate) const HOOK_DIFFERENCE: &str = "hook-difference";
const NUDGE_ACTION: &str = "nudge";
/// The final line of every fleet overview turn. The send helper reads it to
/// know that a reseat continuation carries a joined overview, which waits for
/// a running turn's boundary like the overview's own turn.
pub const OVERVIEW_TRAILER: &str = "— overview; declare done.";

/// Hex digits of one FNV-1a 64 digest: each half of an overview hash.
const DIGEST_HEX: usize = 16;

/// Whether the `NEEDS YOU` set in `current` differs from the one in the
/// last delivered `prior` hash, both from the overview's semantic hash. A prior hash
/// without that half (none delivered, or written before it existed) proves
/// no change, so it never bypasses the overview spacing.
#[must_use]
pub fn needs_changed(prior: Option<&str>, current: &str) -> bool {
    match (prior.and_then(needs_half), needs_half(current)) {
        (Some(prior), Some(current)) => prior != current,
        _ => false,
    }
}

/// Whether the last delivered `prior` hash names the same fleet as `current`,
/// both from the overview's semantic hash. A legacy prior of the fleet digest alone,
/// written before the `NEEDS YOU` half existed, is the same fleet when it
/// equals `current`'s fleet half: an upgrade spends no turn on an unchanged
/// fleet.
#[must_use]
pub fn same_overview(prior: Option<&str>, current: &str) -> bool {
    prior.is_some_and(|prior| {
        prior == current || (prior.len() == DIGEST_HEX && current.get(..DIGEST_HEX) == Some(prior))
    })
}

/// The `NEEDS YOU` half of an overview hash, when it has one.
fn needs_half(hash: &str) -> Option<&str> {
    hash.get(DIGEST_HEX..)
        .filter(|half| half.len() == DIGEST_HEX)
}

/// The action the orchestrator's fleet-overview prompt carries: its own, so a
/// changed overview is never read as the idle nudge that lapses a `done`.
pub(crate) const SWEEP_NUDGE_ACTION: &str = "sweep-nudge";

/// The action a standalone desk-stale tick was journaled under before the
/// desk line rode only overview turns. Older journals still carry it: it
/// paints the pane like a sweep nudge and is no overview.
pub(crate) const DESK_TICK_ACTION: &str = "desk-tick";

/// The journal action of an automatic reseat notice or continuation.
pub const AUTO_RESEAT_NOTICE_ACTION: &str = "auto-reseat-notice";
/// The action that submits a reseat continuation an earlier cycle left in the
/// orchestrator's composer: the watchdog's helper call carries it, and so does
/// the row journaled before its one Enter, which allows no second.
pub(crate) const AUTO_RESEAT_RECOVER_ACTION: &str = "auto-reseat-recover";
/// The action of the one turn that hands a running orchestrator seat the
/// current charter (D5): its own, so it never reads as a nudge or an overview.
pub(crate) const CHARTER_UPDATE_ACTION: &str = "charter-update";
/// The action of the one turn that hands a running orchestrator seat the
/// owner's changed standing rules: its own, so it never reads as a charter
/// update, a nudge or an overview.
pub(crate) const RULES_UPDATE_ACTION: &str = "rules-update";
/// The action of the one turn that hands a running lead-role seat its current
/// rendered instructions: its own, so it never reads as a charter update, a
/// nudge or a peer message.
pub(crate) const INSTRUCTIONS_UPDATE_ACTION: &str = "instructions-update";

/// The watchdog turns that replace a seat's context with a saved document.
pub(crate) fn context_update(action: &str) -> bool {
    matches!(
        action,
        CHARTER_UPDATE_ACTION | INSTRUCTIONS_UPDATE_ACTION | RULES_UPDATE_ACTION
    )
}

/// Only the watchdog writes these summaries, after the delivery returned.
pub(crate) fn pending_update(row: &Event) -> bool {
    row.actor == WATCHDOG_ACTOR
        && context_update(&row.action)
        && row
            .summary
            .as_deref()
            .is_some_and(|text| text.contains(" update unconfirmed;"))
}

/// The action of the one record a start leaves when the seat's instructions
/// proof could be neither written nor removed, and the watchdog when the claim
/// of an update turn could not be settled.
pub(crate) const INSTRUCTIONS_PROOF_ACTION: &str = "instructions-proof";
/// The action telling a `waiting-agent` seat its `--on` target moved; its `ref`
/// is the transition's ordinal.
pub(crate) const TARGET_MOVED_ACTION: &str = "target-moved";

/// Whether `event`'s actor IS the seat at `slot` / `agent` in `session` — the
/// ROUTING KEY when the record carries one, the display name ONLY for a
/// keyless legacy record. THE rule the daemon and the read side share: a
/// declaration and the event that proves its currency must be judged by the
/// same key, or a rename-back history lets one incarnation's event stand in
/// for another's.
///
/// This spelling knows the session by NAME alone, which is exact for every
/// record that carries no session id (`state`, `alert`, `spawn`, `limit`, …).
/// A request reader, whose `ask`/`review`/`reply` records are pinned by id,
/// asks [`event_is_actor_in`] with the session's id instead.
#[must_use]
pub fn event_is_actor(event: &Event, session: &str, slot: &str, agent: &str) -> bool {
    event_is_actor_in(event, SessionKey::named(session), slot, agent)
}

/// [`event_is_actor`] for a reader that knows its session's id: a record
/// pinned by id matches across a rename and never through a reused name.
#[must_use]
pub fn event_is_actor_in(event: &Event, session: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    match event.actor_identity() {
        // No routing key at all: the display name is all there is, unless it
        // is one ae owns (`ae`, `human`, `watchdog`). Spawn refuses those
        // names, so a keyless record under one is the daemon's or a sender
        // speaking for it, whatever its action, never a seat's own activity.
        Identity::Display(name) => name == agent && !crate::config::is_reserved_actor(name),
        identity @ (Identity::Routed { .. } | Identity::Stable { .. }) => {
            identity.matches(session.seat(slot))
        }
        // Partial, present-and-empty or an unusable id: routed, to nobody
        // nameable.
        Identity::Unassociated => false,
    }
}

/// Whether `event` is ADDRESSED TO that seat — the mirror of
/// [`event_is_actor`] on the target side, same routing-key rule.
#[must_use]
pub fn event_is_addressed_to(event: &Event, session: &str, slot: &str, agent: &str) -> bool {
    event_is_addressed_to_in(event, SessionKey::named(session), slot, agent)
}

/// [`event_is_addressed_to`] for a reader that knows its session's id.
#[must_use]
pub fn event_is_addressed_to_in(
    event: &Event,
    session: SessionKey<'_>,
    slot: &str,
    agent: &str,
) -> bool {
    match event.target_identity() {
        Some(identity @ (Identity::Routed { .. } | Identity::Stable { .. })) => {
            identity.matches(session.seat(slot))
        }
        Some(Identity::Display(name)) => {
            name == agent || is_cross_session_form(name, session.name, agent)
        }
        // Half a routing key addresses nobody, and neither does no target.
        Some(Identity::Unassociated) | None => false,
    }
}

/// Whether `name` is the `@<session>:<agent>` spelling of THIS session's agent.
fn is_cross_session_form(name: &str, session: &str, agent: &str) -> bool {
    name.strip_prefix('@')
        .and_then(|rest| rest.strip_prefix(session))
        .and_then(|rest| rest.strip_prefix(':'))
        .is_some_and(|rest| rest == agent)
}

/// One relevant record TOGETHER WITH the verdict the routing owner already
/// made about it.
///
/// The verdict travels with the record so no consumer re-derives ownership
/// with a weaker rule: `is_own` is [`event_is_actor`]'s answer, computed ONCE
/// here. A rename-style STALE DISPLAY with correct routing is the case that
/// kills a re-derivation — the owner says own, a display check says inbound,
/// and two consumers would split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "selection facts are consumed independently by distinct declaration-state arms"
)]
pub struct Relevant<'a> {
    /// The selected record.
    pub event: &'a Event,
    /// [`event_is_actor`]'s answer: this record's ACTOR is the seat, by its
    /// routing key when one is present, by display only for a keyless legacy
    /// record.
    pub is_own: bool,
    /// Whether the walk stepped past the watchdog's own nudges to reach it.
    pub looked_past_nudge: bool,
    /// Whether the walk stepped past a delivered done challenge.
    pub looked_past_done_challenge: bool,
    /// Whether the walk stepped past a delivered wait challenge. Ignored for
    /// a MATCHING wait declaration (the challenge is part of its episode) but
    /// ends `waiting-user` currency, like every other crossed challenge.
    pub looked_past_wait_challenge: bool,
    /// Whether the walk stepped past an abandoned watchdog delivery.
    pub looked_past_abandoned: bool,
}

pub const DEFAULT_DONE_CONFIRMATIONS: u8 = 2;
pub(crate) const DONE_CHALLENGE_ACTION: &str = "done-challenge";
/// The watchdog's one continuation turn for a seat whose vendor-limit reset
/// has passed. Its own wire action, never the nudge's: the journal row's `ref`
/// is the reset epoch, the restart half of the one-wake-per-reset proof.
pub(crate) const LIMIT_WAKE_ACTION: &str = "limit-wake";
/// A checked turn to the orchestrator under a possibly stale limit row.
pub const LIMIT_PROBE_ACTION: &str = "limit-probe";
/// The same words identify the echo when the vendor refuses the turn.
pub const LIMIT_PROBE_TEXT: &str = "ae checked this seat. An old usage limit line may still be on screen. Read the overview with ae brief and continue.";
/// The watchdog's proof challenge for a `waiting-agent`/`blocked` declaration.
/// A NEW wire action (not `done-challenge` reused): the two folds match
/// challenges by action, and sharing one would let a wait challenge arm a done
/// confirmation. Both wait states share it, so the summary names the state.
pub(crate) const WAIT_CHALLENGE_ACTION: &str = "wait-challenge";
/// One unchanged `done` confirmation without a paste. The launch witness
/// and the exact `confirmation n/m` summary identify its episode and slot.
pub const DONE_HELD_ACTION: &str = "done-held";
/// The watchdog's journal-only record that a due wait challenge is held
/// (#225): one per hold reason and proof episode, never per cycle. It paints
/// no pane: the ref is the launch witness, the summary
/// [`wait_held_summary`], read back only through
/// [`crate::events::Event::wait_held`].
pub const WAIT_HELD_ACTION: &str = "wait-held";

/// Why a due wait challenge is held (#225). Ordered: a `Target` hold is
/// stronger than an `Unchanged` one, so an episode first held unchanged
/// records once more when its target hold starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HoldReason {
    /// Nothing changed since the seat's proof: no actionable news and an
    /// unmoved frame.
    Unchanged,
    /// The seat's direct same-session `--on` target holds `working` with
    /// fresh motion.
    Target,
}

impl HoldReason {
    /// The reason word a `wait-held` record carries.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Target => "target",
        }
    }
}

/// What the wait fold knows about the episode's `wait-held` records (#225).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldWitness {
    /// The strongest reason recorded since the newest proof.
    pub reason: HoldReason,
    /// No `wait-challenge` record of this wait (delivered or an attempt)
    /// follows the newest `wait-held` record.
    pub open: bool,
}

/// A `wait-held` record's summary: `<state> held: unchanged`, or
/// `waiting-agent held: target on <agent>`.
/// [`crate::events::Event::wait_held`] is the one reader.
#[must_use]
pub fn wait_held_summary(state: WaitState, reason: HoldReason, on: Option<&str>) -> String {
    let head = format!("{} held: {}", state.as_str(), reason.word());
    match (reason, on) {
        (HoldReason::Target, Some(agent)) => format!("{head} on {agent}"),
        _ => head,
    }
}

/// Which proof challenge a watchdog record carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Challenge {
    /// A `done-challenge`.
    Done,
    /// A `wait-challenge` for this declared wait state.
    Wait(WaitState),
}

/// A challenge record's summary: `confirmation n/m`, behind the wait state's
/// word for a wait challenge. [`challenge_named`] is the one reader.
#[must_use]
pub(crate) fn challenge_summary(challenge: Challenge, number: u8, required: u8) -> String {
    match challenge {
        Challenge::Done => format!("confirmation {number}/{required}"),
        Challenge::Wait(state) => format!("{} confirmation {number}/{required}", state.as_str()),
    }
}

/// The challenge a record's summary carries, or `None`: the ONE grammar. The
/// challenge summary is the whole LAST `; ` clause — a delivery-abandoned
/// record puts it after its refusal reason — optionally behind the
/// `[unconfirmed] ` head, and a refused-pre-paste tail
/// ([`crate::send::REFUSED_PRE_PASTE`]) is cut off first. Exact: the digits
/// are digits, and nothing may sit around the challenge in its clause.
#[must_use]
pub fn challenge_named(summary: &str) -> Option<Challenge> {
    let body = summary
        .split_once(crate::send::REFUSED_PRE_PASTE)
        .map_or(summary, |(body, _)| body);
    let clause = body.rsplit_once("; ").map_or(body, |(_, clause)| clause);
    let unconfirmed = crate::tracked::unconfirmed_summary("");
    let clause = clause.strip_prefix(unconfirmed.as_str()).unwrap_or(clause);
    let (challenge, count) = if let Some(count) = clause.strip_prefix("confirmation ") {
        (Challenge::Done, count)
    } else {
        let (word, count) = clause.split_once(" confirmation ")?;
        let state = [WaitState::WaitingAgent, WaitState::Blocked]
            .into_iter()
            .find(|state| state.as_str() == word)?;
        (Challenge::Wait(state), count)
    };
    let (number, required) = count.split_once('/')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    (digits(number) && digits(required)).then_some(challenge)
}

/// Whether a `wait-challenge` record, or its abandonment, names `state`.
fn wait_challenge_names(summary: Option<&str>, state: WaitState) -> bool {
    summary.and_then(challenge_named) == Some(Challenge::Wait(state))
}

/// The actor prefixes of the chat bridges: a delivery carrying one is a human
/// writing to the seat from outside the terminal.
pub(crate) const HUMAN_BRIDGE_ACTORS: [&str; 2] = ["telegram:", "discord:"];

/// Only direct console asks carry the human's own turn. An orchestrator
/// also uses the console address, even for an interim instruction.
pub(crate) fn direct_console_ask(event: &Event) -> bool {
    event.actor == crate::tracked::CONSOLE_SINK
        && event.action == crate::tracked::Kind::Ask.action()
        && event.relay_origin.is_none()
        && event.relay_mode.is_none()
        && event.owner_input.is_none()
}

/// Whether `event`, relevant to the seat and NEWER than its `state`
/// declaration, ends that declaration — the ONE table the currency walk and
/// both episode folds read, so the daemon and `ae list` cannot split.
///
/// - the watchdog's own records never end one: it is neither the seat nor the
///   human, and its challenge footprints are judged by the `looked_past_*`
///   flags instead;
/// - a `session-id-replaced` record never ends one: it audits a bookkeeping
///   move of the seat's conversation id, not work, a message or the human;
/// - the seat's own newer declaration always does;
/// - a human through a chat bridge always does;
/// - a direct console ask, even unconfirmed, ends every wait. A relay, even
///   unconfirmed, ends `waiting-agent` (the ruling it waits for) and otherwise
///   counts like a peer ask. Abandoned deliveries and withdrawals reach nobody;
/// - `waiting-user` and `blocked` hold through everything else — the seat's
///   own chasing, a peer's message, pane churn;
/// - `waiting-agent` also ends on a reply to one of the seat's OWN asks or
///   reviews (`own_requests`, their request ids) — the answer it waits for;
/// - `done` ends on any other record that is not [`is_informational`] — a
///   send to the seat, or its own send, memo, reply, retire or cancel, asks
///   nothing of it (#225, F576);
/// - every state that quiets nothing ends on any other record.
#[must_use]
pub fn ends_quiet(state: &str, event: &Event, is_own: bool, own_requests: &[&str]) -> bool {
    if event.actor == WATCHDOG_ACTOR
        || event.action == crate::session_launch::capture::SESSION_ID_REPLACED_ACTION
        || crate::birth::is_family(&event.action)
        || crate::tracked::is_paste_diagnostic(&event.action)
    {
        return false;
    }
    if is_own && event.declared_state().is_some() {
        return true;
    }
    if !is_own && event.actor == crate::tracked::CONSOLE_SINK {
        if direct_console_ask(event) {
            return true;
        }
        if event.action != crate::tracked::Kind::Ask.action() {
            return false;
        }
    }
    if !is_own
        && HUMAN_BRIDGE_ACTORS
            .iter()
            .any(|prefix| event.actor.starts_with(prefix))
    {
        return true;
    }
    match state {
        "waiting-user" | "blocked" => false,
        "waiting-agent" => {
            !is_own
                && (event.actor == crate::tracked::CONSOLE_SINK
                    || event.action == crate::reply::ACTION
                        && event
                            .reference
                            .as_deref()
                            .is_some_and(|id| own_requests.contains(&id)))
        }
        // #225 / F576: a `done` seat stays done through traffic that asks it
        // for nothing.
        "done" => !is_informational(event, is_own),
        _ => true,
    }
}

/// The seat's OWN actions that carry information and ask nothing of anyone:
/// a message, a memo, an answer, a retire, a withdrawal or a board update.
const OWN_INFORMATIONAL: [&str; 6] = [
    crate::send::ACTION,
    "memo",
    crate::reply::ACTION,
    "retire",
    "cancel",
    crate::desk::ACTION,
];

/// Whether `event` is information that asks nothing of the seat (#225, F576):
/// the seat's own send, memo, reply, retire, cancel or board update, or a
/// `send` addressed to it. Everything else — an ask, a review, a reply to the
/// seat, a spawn, an accept, the human, an action this table does not know — is
/// actionable, the safe direction. The watchdog's and the birth family's
/// records are neither: [`ends_quiet`] judges them first.
///
/// ONE table, read only through [`ends_quiet`] and the two proof folds, so the
/// daemon and `ae list` cannot split on it.
#[must_use]
pub fn is_informational(event: &Event, is_own: bool) -> bool {
    if event.actor == WATCHDOG_ACTOR || crate::birth::is_family(&event.action) {
        return false;
    }
    if is_own {
        OWN_INFORMATIONAL.contains(&event.action.as_str())
    } else {
        event.action == crate::send::ACTION
    }
}

/// Whether `event` is one of the watchdog's challenges. A fold judges its own
/// kind above and a CROSSED one resets the episode (#144), so a fold asks
/// this before [`ends_quiet`], which leaves every watchdog record standing.
fn is_challenge(event: &Event) -> bool {
    event.actor == WATCHDOG_ACTOR
        && (event.action == DONE_CHALLENGE_ACTION || event.action == WAIT_CHALLENGE_ACTION)
}

/// Whether `event` is the seat's own ask or review, whose request id a reply
/// answers.
fn is_own_request(event: &Event, is_own: bool) -> bool {
    is_own
        && (event.action == crate::tracked::Kind::Ask.action()
            || event.action == crate::tracked::Kind::Review.action())
}

/// A local retirement ends both routed history by slot and display-only
/// declarations by name. A launch change alone preserves both histories.
pub(crate) fn since_retirement<'a>(events: &'a [Event], slot: &str, agent: &str) -> &'a [Event] {
    events
        .rsplit(|event| {
            event.action == "retire"
                && (event.target_slot.value() == Some(slot)
                    || (!agent.is_empty() && event.target.as_deref() == Some(agent)))
        })
        .next()
        .unwrap_or_default()
}

/// The newest event relevant to the seat at `slot`/`agent` in `session`, with
/// the ownership verdict and whether the walk stepped past any of the
/// watchdog's own nudges to reach it — the SELECTION half of the quiet
/// decision that [`quiet_reason`] then classifies, and the read side's
/// currency proof.
///
/// The walk is STATE-AWARE: it steps past every record newer than the seat's
/// own newest declaration that [`ends_quiet`] says leaves that declaration
/// standing, so what it returns is the declaration itself or the record that
/// ended it. The watchdog's own records are never returned.
///
/// ONE owner: the daemon and `session::agent_entries` both call this, with the
/// same routing key the declaration itself is matched by. The verdict is part
/// of the return value, so it is the ONLY ownership derivation a consumer can
/// use.
#[must_use]
pub fn latest_relevant_event<'a>(
    events: &'a [Event],
    session: &str,
    slot: &str,
    agent: &str,
) -> Option<Relevant<'a>> {
    let events = since_retirement(events, slot, agent);
    let declared = events
        .iter()
        .rev()
        .find(|event| {
            event.declared_state().is_some() && event_is_actor(event, session, slot, agent)
        })
        .and_then(Event::declared_state);
    let own_requests: Vec<&str> = if declared == Some("waiting-agent") {
        events
            .iter()
            .filter(|event| is_own_request(event, event_is_actor(event, session, slot, agent)))
            .filter_map(|event| event.reference.as_deref())
            .collect()
    } else {
        Vec::new()
    };
    let mut looked_past_nudge = false;
    let mut looked_past_done_challenge = false;
    let mut looked_past_wait_challenge = false;
    let mut looked_past_abandoned = false;
    for event in events.iter().rev() {
        let is_own = event_is_actor(event, session, slot, agent);
        let diagnostic = crate::tracked::is_paste_diagnostic(&event.action);
        if diagnostic || !is_own && !event_is_addressed_to(event, session, slot, agent) {
            continue;
        }
        if event.actor == WATCHDOG_ACTOR {
            match event.action.as_str() {
                NUDGE_ACTION => looked_past_nudge = true,
                DONE_CHALLENGE_ACTION => looked_past_done_challenge = true,
                WAIT_CHALLENGE_ACTION => looked_past_wait_challenge = true,
                // Only an abandoned CHALLENGE is a footprint; an abandoned
                // nudge or quota ask is the watchdog's own traffic.
                crate::tracked::ABANDONED_ACTION
                    if event.summary.as_deref().and_then(challenge_named).is_some() =>
                {
                    looked_past_abandoned = true;
                }
                _ => {}
            }
            continue;
        }
        if declared.is_some_and(|state| !ends_quiet(state, event, is_own, &own_requests)) {
            continue;
        }
        return Some(Relevant {
            event,
            is_own,
            looked_past_nudge,
            looked_past_done_challenge,
            looked_past_wait_challenge,
            looked_past_abandoned,
        });
    }
    None
}

/// A self-declared state that tells the watchdog to stop nudging, in its four
/// answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietKind {
    /// `done` — complete or paused.
    Done,
    /// `waiting-user` — needs human input.
    WaitingUser,
    /// `waiting-agent` — waiting on another ae agent, while fresh.
    WaitingAgent,
    /// `blocked` — stuck on an external dependency, or a `waiting-agent`
    /// past its ceiling.
    Blocked,
}

/// The quiet state a seat's LATEST RELEVANT event declares, or `None`.
///
/// Ownership is the VERDICT's ([`Relevant::is_own`]) — this function never
/// compares the event's actor to a name again, because that display check is
/// exactly the weaker rule a routing-aware owner exists to replace: a
/// rename-style stale display with correct routing would be condemned as
/// "inbound news" here while the read side calls it the seat's own
/// declaration.
#[must_use]
pub fn quiet_reason(relevant: &Relevant<'_>) -> Option<QuietKind> {
    if !declaration_current(relevant) {
        return None;
    }
    // `declared_state` already folds a bare `action = done` record into `done`.
    let kind = match relevant.event.declared_state()? {
        "done" => QuietKind::Done,
        "waiting-user" => QuietKind::WaitingUser,
        "waiting-agent" => QuietKind::WaitingAgent,
        "blocked" => QuietKind::Blocked,
        _ => return None, // `working`, or a ref that declares no state
    };
    Some(kind)
}

/// Whether the selected record is the seat's still-current declaration.
#[must_use]
pub fn declaration_current(relevant: &Relevant<'_>) -> bool {
    if !relevant.is_own {
        return false;
    }
    let Some(state) = relevant.event.declared_state() else {
        return false;
    };
    // Each state's OWN challenge footprints — delivered or abandoned — are
    // part of its episode and ignored; a CROSSED or foreign footprint ends
    // currency, so the read side can never print a plain confirmed state over
    // a challenge the fold already reset.
    if state == "done" {
        !relevant.looked_past_nudge && !relevant.looked_past_wait_challenge
    } else if state == "waiting-agent" || state == "blocked" {
        !relevant.looked_past_done_challenge
    } else {
        !relevant.looked_past_done_challenge
            && !relevant.looked_past_wait_challenge
            && !relevant.looked_past_abandoned
    }
}

/// The quota pass's two delivery actions, the advisory and the checkpoint ask,
/// spelled once in this layer for every reader here.
pub(crate) const QUOTA_DELIVERY_ACTIONS: [&str; 2] = [
    crate::quota::action::ADVISORY,
    crate::quota::action::CHECKPOINT,
];

/// The marker a delivery refused before its paste carries in its summary
/// (`send::REFUSED_PRE_PASTE`), named once in this layer.
pub(crate) const PRE_PASTE_MARKER: &str = crate::send::REFUSED_PRE_PASTE;

/// The watchdog's newest delivery to the seat that may have reached its pane —
/// an idle or sweep nudge, a desk-stale tick, an automatic reseat continuation, a challenge, a
/// quota advisory or checkpoint ask, or the one quiet-period wake (not its
/// `quiet-expired` receipt or a `quiet-wake-held` record, which paint nothing),
/// or an owner-configured wake turn (not its slot claim or skip record),
/// unconfirmed ones included because they may have landed. A challenge
/// refused before its paste painted nothing, so it is not one.
#[must_use]
pub fn last_watchdog_delivery(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
) -> Option<crate::time::Timestamp> {
    let painting = [
        NUDGE_ACTION,
        SWEEP_NUDGE_ACTION,
        DESK_TICK_ACTION,
        DONE_CHALLENGE_ACTION,
        WAIT_CHALLENGE_ACTION,
        TARGET_MOVED_ACTION,
        QUOTA_DELIVERY_ACTIONS[0],
        QUOTA_DELIVERY_ACTIONS[1],
        quietbound::WAKE_ACTION,
        schedwake::WAKE_ACTION,
    ];
    let refused = |event: &Event| {
        event
            .summary
            .as_deref()
            .is_some_and(|summary| summary.contains(PRE_PASTE_MARKER))
    };
    events
        .iter()
        .rev()
        .find(|event| {
            event.actor == WATCHDOG_ACTOR
                && (painting.contains(&event.action.as_str())
                    || (event.action == AUTO_RESEAT_NOTICE_ACTION
                        && event
                            .reference
                            .as_deref()
                            .is_some_and(crate::archive::is_canonical_uuid)))
                && event_is_addressed_to(event, session, slot, agent)
                && !refused(event)
        })
        .map(|event| event.ts)
}

/// Whether the human's own input in the seat's pane ends its wait: a client
/// viewing the pane gave input (`activity`, epoch seconds) STRICTLY after both
/// the declaration and the watchdog's newest delivery there. The delivery
/// bound caps what a stray input costs at one nudge: the nudge it lets through
/// re-arms the hold.
#[must_use]
pub fn human_input_ends_wait(
    activity: Option<u64>,
    declared: crate::time::Timestamp,
    last_delivery: Option<crate::time::Timestamp>,
) -> bool {
    let bound = last_delivery.map_or(declared.epoch(), |at| at.epoch().max(declared.epoch()));
    activity
        .and_then(|epoch| i64::try_from(epoch).ok())
        .is_some_and(|epoch| epoch > bound)
}

/// Whether a watchdog challenge footprint belongs to this seat incarnation:
/// its `ref` is the launch witness, or, with no witness, it carries no `ref`.
fn launch_matches(event: &Event, launch: Option<&str>) -> bool {
    launch.map_or(event.reference.is_none(), |id| {
        event.reference.as_deref() == Some(id)
    })
}

/// Follow the same unreachable failure as `session::alerts_since_in` for one seat.
/// A newer prompt or its retraction leaves that failure standing.
#[derive(Default)]
pub(crate) struct DeliveryAlert {
    started: Option<i64>,
    standing: bool,
}

impl DeliveryAlert {
    pub(crate) fn since(started: Option<i64>) -> Self {
        Self {
            started,
            standing: false,
        }
    }

    /// The session start bounds failures, never declarations or landed questions.
    pub(crate) fn counts(&self, event: &Event) -> bool {
        self.started.is_none_or(|start| event.ts.epoch() >= start)
    }

    /// Read one row with the routing verdicts for the seat that owes the proof.
    /// A landed challenge must still be read as a challenge by the caller.
    pub(crate) fn recovered(&mut self, event: &Event, own: bool, addressed: bool) -> bool {
        if !self.counts(event) {
            return false;
        }
        // The free box can also clear a seat alert raised by peer refusals alone.
        if addressed && crate::events::box_recovered(event) {
            self.standing = false;
            return true;
        }
        if addressed && event.action == "alert" && crate::events::unreachable_word(event) {
            self.standing = true;
            return false;
        }
        if !self.standing {
            return false;
        }
        let recovered =
            addressed && (crate::events::landed(event) || crate::events::unreachable_word(event));
        let active = own && !matches!(event.alert_meaning(), AlertMeaning::Raised(_));
        if recovered || active {
            self.standing = false;
            return true;
        }
        false
    }
}

/// What one relevant record does to a progress episode, as one fold judges
/// it: the first row of that fold's table the record matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Leaves the episode as it is.
    Skip,
    /// Ends the episode.
    Reset,
    /// A failed delivery of the fold's own challenge.
    Attempt,
    /// The fold's own challenge reached the pane.
    Delivered,
    /// The seat's own declaration of the tracked state.
    Proof,
    /// A record the wait outlives that is not the watchdog's (#225).
    News,
    /// Information the quiet state outlives that asks nothing of the seat
    /// ([`is_informational`]): it moves the settle point, never the proof.
    Info,
    /// The watchdog's `done-held` record: an observed unchanged proof that may
    /// credit one confirmation (admission in [`done_progress_proof`]).
    Held,
}

/// The fold's OWN challenge record, past any state filter: another
/// incarnation's ends the episode, an unconfirmed one is a failed attempt.
fn challenge_step(event: &Event, launch: Option<&str>) -> Step {
    if !launch_matches(event, launch) {
        Step::Reset
    } else if crate::tracked::summary_is_unconfirmed(event.summary.as_deref()) {
        Step::Attempt
    } else {
        Step::Delivered
    }
}

/// [`done_progress`]'s table. Every failed push is durable with this launch
/// reference: an unconfirmed done-challenge (a refused-pre-paste one
/// included) or a delivery-abandoned record, so attempts bound the pushes.
/// With no launch witness a ref-less abandoned ordinary nudge also counts:
/// that degraded mode suppresses challenges sooner, the conservative
/// direction, and still raises the alert.
fn done_step(event: &Event, own: bool, launch: Option<&str>) -> Step {
    let watchdog = event.actor == WATCHDOG_ACTOR;
    // A held challenge reserves this turn until the next proof. This
    // credits no confirmation and prevents the same paste on a later cycle.
    if watchdog && crate::tracked::reserved_action(event).0 == DONE_CHALLENGE_ACTION {
        challenge_step(event, launch)
    } else if watchdog && event.action == crate::tracked::ABANDONED_ACTION {
        if launch_matches(event, launch) {
            Step::Attempt
        } else {
            Step::Skip
        }
    } else if watchdog && event.action == NUDGE_ACTION {
        Step::Skip
    } else if watchdog && event.action == DONE_HELD_ACTION {
        if launch_matches(event, launch) {
            Step::Held
        } else {
            Step::Skip
        }
    } else if own && event.declared_state() == Some("done") {
        Step::Proof
    } else if is_challenge(event) || ends_quiet("done", event, own, &[]) {
        Step::Reset
    } else if is_informational(event, own) {
        Step::Info
    } else {
        Step::Skip
    }
}

/// [`wait_progress`]'s table for `state`. A challenge or abandonment naming
/// another state is neither ours nor news; a challenge is judged by its state
/// BEFORE its launch, so only our own state's challenge from another launch
/// resets. Same journal bound on failed pushes as [`done_step`].
fn wait_step(
    event: &Event,
    own: bool,
    launch: Option<&str>,
    state: WaitState,
    own_requests: &[&str],
) -> Step {
    let watchdog = event.actor == WATCHDOG_ACTOR;
    let (action, summary) = crate::tracked::reserved_action(event);
    let names_state = || wait_challenge_names(summary, state);
    if watchdog && action == WAIT_CHALLENGE_ACTION {
        if names_state() {
            challenge_step(event, launch)
        } else {
            Step::Skip
        }
    } else if crate::tracked::is_paste_diagnostic(&event.action) {
        Step::Skip
    } else if watchdog && event.action == crate::tracked::ABANDONED_ACTION {
        if launch_matches(event, launch) && names_state() {
            Step::Attempt
        } else {
            Step::Skip
        }
    } else if watchdog && event.action == NUDGE_ACTION {
        Step::Skip
    } else if watchdog && event.action == WAIT_HELD_ACTION {
        // Telemetry of this launch's hold of this state, read only through
        // the typed reader: never a proof, attempt, news or reset (#225).
        let ours = event.wait_held().is_some_and(|(held, _, _)| held == state);
        if ours && launch_matches(event, launch) {
            Step::Held
        } else {
            Step::Skip
        }
    } else if own && event.declared_state() == Some(state.as_str()) {
        Step::Proof
    } else if is_challenge(event) || ends_quiet(state.as_str(), event, own, own_requests) {
        Step::Reset
    } else if watchdog {
        Step::Skip
    } else if is_informational(event, own) {
        Step::Info
    } else {
        Step::News
    }
}

/// One proof episode of a quiet declaration: what [`done_progress`] and
/// [`wait_progress`] both carry forward through the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Episode {
    /// Proofs credited by answering a delivered challenge — and, for `done`,
    /// the unchanged proofs admitted from a `done-held` record (#225).
    confirmations: u8,
    /// The declaration the challenge cadence runs from.
    anchor: crate::time::Timestamp,
    /// The delivered challenge still awaiting its proof.
    outstanding: Option<crate::time::Timestamp>,
    /// Failed challenge deliveries, so a restart cannot reopen the budget.
    attempts: u32,
}

/// Where an [`Episode`] stands at `now`, before a fold names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Declared, challenge not yet due.
    Provisional,
    /// Past its due age with no outstanding challenge.
    ChallengeDue { age: u64 },
    /// A delivered challenge awaits proof.
    Challenged,
    /// The outstanding challenge went unanswered for a whole cadence.
    Lapsed,
}

impl Episode {
    /// A fresh episode anchored at the declaration `at`.
    const fn open(at: crate::time::Timestamp) -> Self {
        Self {
            confirmations: 0,
            anchor: at,
            outstanding: None,
            attempts: 0,
        }
    }

    /// One failed challenge delivery.
    const fn attempt(&mut self) {
        self.attempts = self.attempts.saturating_add(1);
    }

    /// A delivered challenge: the FIRST one stays outstanding until a proof.
    const fn deliver(&mut self, at: crate::time::Timestamp) {
        if self.outstanding.is_none() {
            self.outstanding = Some(at);
        }
    }

    /// A proof answering the outstanding challenge: credit, re-anchor, clear.
    const fn credit(&mut self, at: crate::time::Timestamp) {
        self.confirmations = self.confirmations.saturating_add(1);
        self.anchor = at;
        self.outstanding = None;
    }

    /// A duplicate or out-of-order journal row cannot earn another slot.
    fn credit_held(&mut self, event: &Event, required: u8, answered: bool) {
        let next = self.confirmations.saturating_add(1);
        if self.outstanding.is_none()
            && (answered || (self.confirmations > 0 && next == required))
            && event.summary.as_deref()
                == Some(challenge_summary(Challenge::Done, next, required).as_str())
        {
            self.confirmations = next;
        }
    }

    /// A `done` declaration at `at`: credited only when it answers a
    /// delivered challenge; a proactive one leaves the episode and its anchor
    /// alone; with no episode it opens one.
    fn prove(done: &mut Option<Self>, at: crate::time::Timestamp) {
        match done.as_mut() {
            Some(episode) if episode.outstanding.is_some() => episode.credit(at),
            Some(_) => {}
            None => *done = Some(Self::open(at)),
        }
    }

    /// The phase at `now`: an outstanding challenge lapses after `cadence`;
    /// otherwise the next challenge is due `due_after` seconds past the anchor.
    /// Both ages are AWAKE seconds: `slept` names the host suspensions that do
    /// not count. A clock behind either instant reads as age zero.
    fn phase(
        &self,
        now: crate::time::Timestamp,
        cadence: u64,
        due_after: u64,
        slept: &Suspensions,
    ) -> Phase {
        let now = now.epoch();
        if let Some(challenged_at) = self.outstanding {
            return if slept.awake_secs(challenged_at.epoch(), now) >= cadence {
                Phase::Lapsed
            } else {
                Phase::Challenged
            };
        }
        let age = slept.awake_secs(self.anchor.epoch(), now);
        if age >= due_after {
            Phase::ChallengeDue { age }
        } else {
            Phase::Provisional
        }
    }
}

/// A wait [`Episode`], its backoff rung and the `--on` target of its newest
/// proof. The rung counts the CREDITED proofs in a row with no news and no
/// target change between them (#225 spacing, I14 backoff); the Nth-proof
/// re-arm carries it, so a restart re-reads it from the journal alone.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WaitEpisode<'e> {
    episode: Episode,
    rung: u8,
    on: Option<&'e str>,
}

impl<'e> WaitEpisode<'e> {
    /// A fresh wait episode anchored at `at` on `rung`.
    const fn open(at: crate::time::Timestamp, rung: u8, on: Option<&'e str>) -> Self {
        Self {
            episode: Episode::open(at),
            rung,
            on,
        }
    }

    /// A same-state declaration at `at` naming `on`, every appended line
    /// counted (no dedup). Answering a delivered challenge it is credited and
    /// climbs one rung — back to rung 0 when it names another target — and
    /// the Nth such proof re-arms a fresh episode on that rung: waits are never
    /// terminally proven. A proactive one refreshes the anchor and drops to
    /// rung 0; with no episode it opens one.
    fn prove(
        wait: &mut Option<Self>,
        at: crate::time::Timestamp,
        required: u8,
        on: Option<&'e str>,
    ) {
        match wait.as_mut() {
            Some(current) if current.episode.outstanding.is_some() => {
                let rung = if current.on == on {
                    current.rung.saturating_add(1).min(WAIT_RUNG_CAP)
                } else {
                    0
                };
                if current.episode.confirmations.saturating_add(1) >= required {
                    *current = Self::open(at, rung, on);
                } else {
                    current.episode.credit(at);
                    current.rung = rung;
                    current.on = on;
                }
            }
            Some(current) => {
                current.episode.anchor = at;
                current.rung = 0;
                current.on = on;
            }
            None => *wait = Some(Self::open(at, 0, on)),
        }
    }
}

/// Journal-derived progress for the current seat incarnation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoneProgress {
    None,
    Provisional {
        confirmations: u8,
        required: u8,
    },
    ChallengeDue {
        confirmations: u8,
        required: u8,
        done_age_secs: u64,
        /// Failed challenge deliveries reconstructed from this episode's
        /// journal, so a daemon restart cannot reopen the delivery budget.
        attempts: u32,
    },
    Challenged {
        confirmations: u8,
        required: u8,
    },
    Lapsed {
        confirmations: u8,
        required: u8,
    },
    Confirmed,
}

/// What a proof fold knows about the seat's newest proof (#225): the
/// journal half of "nothing changed since the seat's last proof". The pane
/// half is the daemon's (`watchdog_daemon::proof_frame_step`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProofQuiet {
    /// Newest own declaration of the tracked state in the live episode,
    /// credited or proactive.
    pub proof: Option<crate::time::Timestamp>,
    /// No ACTIONABLE relevant record after `proof`: information
    /// ([`is_informational`]) and the watchdog's own records do not count.
    pub unchanged: bool,
    /// Newest of `proof` and every informational relevant record after it.
    pub settle: Option<crate::time::Timestamp>,
    /// This seat received work and its request ledger is clear (done only).
    pub answered: bool,
}

impl ProofQuiet {
    /// A fresh proof at `at`.
    const fn proved(at: crate::time::Timestamp) -> Self {
        Self {
            proof: Some(at),
            unchanged: true,
            settle: Some(at),
            answered: false,
        }
    }

    /// Information at `at` moves the settle point, never behind the proof.
    fn inform(&mut self, at: crate::time::Timestamp) {
        if self.proof.is_some() {
            self.settle = self.settle.max(Some(at));
        }
    }
}

/// Cadences before the FIRST challenge of a done episode. Retries and later
/// challenges keep one cadence.
const FIRST_DONE_CADENCES: u64 = 6;

/// Fold existing parsed records. Without a launch witness, only ref-less
/// challenges count; lifecycle/inbound boundaries still prevent inheritance.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the public fold signature every reader calls: journal, seat routing key, launch witness, clock and both knobs"
)]
pub fn done_progress(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
) -> DoneProgress {
    done_progress_proof(events, session, slot, agent, launch, now, cadence, required).0
}

/// Require positive evidence of work for this seat. A request without an
/// id is invisible to the ledger and therefore cannot prove completion.
fn answered_requests(events: &[Event], session: &str, slot: &str, agent: &str) -> bool {
    let ours = |event: &Event| event_is_addressed_to(event, session, slot, agent);
    let mut received = false;
    for event in events {
        if crate::events::opens_request(&event.action) && ours(event) {
            if event.reference.as_deref().is_none_or(str::is_empty) {
                return false;
            }
            received = true;
        }
    }
    received
        && !crate::requests::ledger::open_requests(events, SessionKey::named(session))
            .into_iter()
            .any(ours)
}

/// [`done_progress`] and its [`ProofQuiet`] — the SAME fold, one owner.
///
/// A matching `done-held` credits one due slot in a live episode without an
/// outstanding question. Closed requests permit credit from zero. Otherwise
/// only the last slot after a real answer qualifies (#225).
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the public fold signature every reader calls: journal, seat routing key, launch witness, clock and both knobs"
)]
pub fn done_progress_proof(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
) -> (DoneProgress, ProofQuiet) {
    done_progress_since(
        events, session, slot, agent, launch, now, cadence, required, None,
    )
}

/// Like [`done_progress_proof`], counting failures only since the session started.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the journal fold also needs the session boundary for refusals"
)]
pub(crate) fn done_progress_since(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
    started: Option<i64>,
) -> (DoneProgress, ProofQuiet) {
    let events = since_retirement(events, slot, agent);
    let mut alert = DeliveryAlert::since(started);
    let mut episode: Option<Episode> = None;
    let mut quiet = ProofQuiet::default();
    let mut last_done: Option<(crate::time::Timestamp, Option<&str>)> = None;
    let mut answered = None;
    for (at, event) in events.iter().enumerate() {
        let own = event_is_actor(event, session, slot, agent);
        let addressed = event_is_addressed_to(event, session, slot, agent);
        if !own && !addressed {
            continue;
        }
        if alert.recovered(event, own, addressed)
            && let Some(current) = episode.as_mut()
        {
            current.attempts = 0;
        }
        match done_step(event, own, launch) {
            Step::Skip | Step::News => {}
            Step::Info => {
                if event.action == "reply" {
                    answered = None;
                }
                quiet.inform(event.ts);
            }
            Step::Held => {
                let Some(current) = episode.as_mut() else {
                    continue;
                };
                // Judge the evidence as it stood BEFORE the held row. A
                // later reply cannot retroactively earn an earlier credit.
                let settled = *answered
                    .get_or_insert_with(|| answered_requests(&events[..at], session, slot, agent));
                current.credit_held(event, required, settled);
            }
            Step::Reset => {
                answered = None;
                episode = None;
                quiet = ProofQuiet::default();
                last_done = None;
            }
            Step::Attempt => {
                if alert.counts(event)
                    && let Some(episode) = episode.as_mut()
                {
                    episode.attempt();
                }
            }
            Step::Delivered => {
                if let Some(episode) = episode.as_mut() {
                    episode.deliver(event.ts);
                }
            }
            Step::Proof => {
                // The legacy dual emit journals one done twice: one proof.
                let signature = (event.ts, event.summary.as_deref());
                if last_done != Some(signature) {
                    last_done = Some(signature);
                    Episode::prove(&mut episode, event.ts);
                    quiet = ProofQuiet::proved(event.ts);
                }
            }
        }
    }
    let Some(episode) = episode else {
        return (DoneProgress::None, ProofQuiet::default());
    };
    quiet.answered = answered.unwrap_or_else(|| answered_requests(events, session, slot, agent));
    let Episode {
        confirmations,
        attempts,
        ..
    } = episode;
    // Confirmation outranks every phase, an outstanding challenge included.
    if required == 0 || cadence == 0 || confirmations >= required {
        return (DoneProgress::Confirmed, quiet);
    }
    let due_after = if confirmations == 0 && attempts == 0 {
        cadence.saturating_mul(FIRST_DONE_CADENCES)
    } else {
        cadence
    };
    let progress = match episode.phase(now, cadence, due_after, &Suspensions::default()) {
        Phase::Provisional => DoneProgress::Provisional {
            confirmations,
            required,
        },
        Phase::ChallengeDue { age } => DoneProgress::ChallengeDue {
            confirmations,
            required,
            done_age_secs: age,
            attempts,
        },
        Phase::Challenged => DoneProgress::Challenged {
            confirmations,
            required,
        },
        Phase::Lapsed => DoneProgress::Lapsed {
            confirmations,
            required,
        },
    };
    (progress, quiet)
}

/// Which wait state a [`wait_progress`] episode tracks. STRICTLY one: a
/// `waiting-agent` proof confirms only a `waiting-agent` episode, a `blocked`
/// proof only a `blocked` one, and a declaration of the other state supersedes
/// into a fresh episode of its own. Escalation never crosses this line — it
/// changes the effective verdict, never the raw declaration's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitState {
    WaitingAgent,
    Blocked,
}

impl WaitState {
    /// The declared-state word this episode tracks.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WaitingAgent => "waiting-agent",
            Self::Blocked => "blocked",
        }
    }
}

/// Journal-derived proof progress for a `waiting-agent`/`blocked` declaration.
///
/// [`done_progress`]'s shape MINUS `Confirmed`: a wait is never terminally
/// proven — the Nth proof re-arms a fresh episode, so a stale self-declared
/// wait is challenged again rather than honoured forever. Disabled knobs
/// (`required == 0` or `cadence == 0`) yield `None`: quiet as before, through
/// the pane baseline alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitProgress {
    /// No episode: no declaration, or superseded news.
    None,
    /// Declared, challenge not yet due.
    Provisional { confirmations: u8, required: u8 },
    /// Declared past the cadence with no outstanding challenge.
    ChallengeDue {
        confirmations: u8,
        required: u8,
        wait_age_secs: u64,
        /// Failed challenge deliveries reconstructed from this episode's
        /// journal, so a daemon restart cannot reopen the delivery budget.
        attempts: u32,
    },
    /// A delivered challenge awaits proof.
    Challenged { confirmations: u8, required: u8 },
    /// The outstanding challenge went unanswered past a further cadence. The
    /// seat KEEPS its quiet verdict — unlike a lapsed done — while the
    /// ordinary nudge budget resumes beside it, so the daemon and `ae list`
    /// never split on classification.
    Lapsed { confirmations: u8, required: u8 },
}

/// Fold the wait episode for `state` over the existing parsed records.
///
/// The contract, beside [`done_progress`]: every appended same-state
/// declaration line counts by APPEND ORDER — no `(ts, summary)` dedup, which
/// exists only for done's dual legacy emit — and a re-declaration with no
/// outstanding challenge refreshes the anchor without credit, while a
/// declaration of the other wait state, `working`, `waiting-user` or `done`,
/// and any other record [`ends_quiet`] says ends the wait, supersede the
/// episode. Watchdog nudge footprints and
/// matching abandoned-challenge footprints are SKIPPED (the abandoned ones
/// still count as attempts): a lapsed challenge's own nudge must not kill the
/// re-ask it belongs to. A `done-challenge` record resets the episode, and a
/// `wait-challenge` record resets a done episode — the safe direction for a
/// pairing no consistent journal produces.
///
/// Spacing (#225): an anchor that is a CREDITED proof — a same-state
/// declaration answering a delivered challenge, or the re-arming Nth proof —
/// with no news after it waits [`unchanged_wait_spacing`]. News is any relevant
/// record that is neither the watchdog's nor information ([`is_informational`])
/// and leaves the wait standing, own or addressed, judged in append order; it
/// and an uncredited re-declaration keep the base cadence.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the public fold signature every reader calls: journal, seat routing key, launch witness, clock, both knobs and the wait state"
)]
pub fn wait_progress(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
    state: WaitState,
) -> WaitProgress {
    wait_progress_proof(
        events, session, slot, agent, launch, now, cadence, required, state,
    )
    .0
}

/// [`wait_progress`] and its [`ProofQuiet`] — the SAME fold, one owner.
/// Information ([`is_informational`]) moves the settle point and keeps both
/// the earned spacing and `unchanged`; other news the wait outlives clears
/// both.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the public fold signature every reader calls: journal, seat routing key, launch witness, clock, both knobs and the wait state"
)]
pub fn wait_progress_proof(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
    state: WaitState,
) -> (WaitProgress, ProofQuiet) {
    let reading = wait_reading(
        events, session, slot, agent, launch, now, cadence, required, state,
    );
    (reading.progress, reading.quiet)
}

/// What [`wait_reading`] reads: the progress, the proof and the backoff rung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitReading {
    /// [`wait_progress`]'s answer.
    pub progress: WaitProgress,
    /// [`wait_progress_proof`]'s proof half.
    pub quiet: ProofQuiet,
    /// The backoff rung: credited proofs in a row with no news and no target
    /// change, capped at [`WAIT_RUNG_CAP`]. It sets the challenge spacing
    /// ([`wait_rung_spacing`]) and the `waiting-agent` ceiling
    /// ([`waiting_agent_ceiling_secs`]).
    pub rung: u8,
    /// The episode's `wait-held` witness (#225): `None` when no record of
    /// this launch follows the newest proof.
    pub held: Option<HoldWitness>,
}

/// The hold witness after one step of the wait fold (#225). A `wait-held`
/// record opens it with the strongest reason since the proof. The next
/// challenge record of this wait, an attempt included, closes it and keeps
/// the reason as the episode's witness. A reset, a proof or an inbound
/// `retire` of the seat (its incarnation ends) clears it.
fn witness_step(
    held: Option<HoldWitness>,
    step: Step,
    event: &Event,
    own: bool,
) -> Option<HoldWitness> {
    match step {
        Step::Held => event.wait_held().map_or(held, |(_, reason, _)| {
            let reason = held.map_or(reason, |known| known.reason.max(reason));
            Some(HoldWitness { reason, open: true })
        }),
        Step::Attempt | Step::Delivered => held.map(|witness| HoldWitness {
            open: false,
            ..witness
        }),
        Step::Reset | Step::Proof => None,
        Step::News if !own && event.action == "retire" => None,
        Step::Skip | Step::Info | Step::News => held,
    }
}

/// The ONE wait fold: [`wait_progress`] and [`wait_progress_proof`] are its
/// projections. Ages are awake seconds: the journal's `host-suspended`
/// records ([`Suspensions`]) do not count toward the challenge cadence.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the public fold signature every reader calls: journal, seat routing key, launch witness, clock, both knobs and the wait state"
)]
pub fn wait_reading(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
    state: WaitState,
) -> WaitReading {
    wait_reading_since(
        events, session, slot, agent, launch, now, cadence, required, state, None,
    )
}

/// Like [`wait_reading`], counting failures only since the session started.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the journal fold also needs the session boundary for refusals"
)]
pub(crate) fn wait_reading_since(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
    now: crate::time::Timestamp,
    cadence: u64,
    required: u8,
    state: WaitState,
    started: Option<i64>,
) -> WaitReading {
    let none = WaitReading {
        progress: WaitProgress::None,
        quiet: ProofQuiet::default(),
        rung: 0,
        held: None,
    };
    if required == 0 || cadence == 0 {
        return none;
    }
    let mut alert = DeliveryAlert::since(started);
    let mut episode: Option<WaitEpisode<'_>> = None;
    let mut quiet = ProofQuiet::default();
    let mut own_requests: Vec<&str> = Vec::new();
    let mut held: Option<HoldWitness> = None;
    for event in since_retirement(events, slot, agent) {
        let own = event_is_actor(event, session, slot, agent);
        let addressed = event_is_addressed_to(event, session, slot, agent);
        if !own && !addressed {
            continue;
        }
        if alert.recovered(event, own, addressed)
            && let Some(current) = episode.as_mut()
        {
            current.episode.attempts = 0;
        }
        if is_own_request(event, own)
            && let Some(id) = event.reference.as_deref()
        {
            own_requests.push(id);
        }
        let step = wait_step(event, own, launch, state, &own_requests);
        held = witness_step(held, step, event, own);
        match step {
            Step::Skip | Step::Held => {}
            Step::Info => quiet.inform(event.ts),
            Step::Reset => {
                episode = None;
                quiet = ProofQuiet::default();
            }
            Step::Attempt => {
                if alert.counts(event)
                    && let Some(current) = episode.as_mut()
                {
                    current.episode.attempt();
                }
            }
            Step::Delivered => {
                if let Some(current) = episode.as_mut() {
                    current.episode.deliver(event.ts);
                }
            }
            Step::Proof => {
                WaitEpisode::prove(&mut episode, event.ts, required, event.wait_on.as_deref());
                quiet = ProofQuiet::proved(event.ts);
            }
            // News the wait outlives: the next challenge drops to the base
            // cadence, and something changed since the proof.
            Step::News => {
                if let Some(current) = episode.as_mut() {
                    current.rung = 0;
                }
                quiet.unchanged = false;
            }
        }
    }
    let Some(WaitEpisode { episode, rung, .. }) = episode else {
        return none;
    };
    let Episode {
        confirmations,
        attempts,
        ..
    } = episode;
    let spacing = wait_rung_spacing(cadence, rung);
    let slept = Suspensions::read(events);
    let progress = match episode.phase(now, cadence, spacing, &slept) {
        Phase::Provisional => WaitProgress::Provisional {
            confirmations,
            required,
        },
        Phase::ChallengeDue { age } => WaitProgress::ChallengeDue {
            confirmations,
            required,
            wait_age_secs: age,
            attempts,
        },
        Phase::Challenged => WaitProgress::Challenged {
            confirmations,
            required,
        },
        Phase::Lapsed => WaitProgress::Lapsed {
            confirmations,
            required,
        },
    };
    WaitReading {
        progress,
        quiet,
        rung,
        held,
    }
}

/// The highest backoff rung: `2^3 = 8` cadences, 40 min at the default 300 s.
pub const WAIT_RUNG_CAP: u8 = 3;

/// How long a target hold may hold a due wait challenge, in seconds from
/// the seat's newest declaration (#225, lead ruling): the top rung's
/// spacing, [`wait_rung_spacing`] at [`WAIT_RUNG_CAP`]. Never renewed by the
/// target's motion.
#[must_use]
pub fn wait_hold_cap(cadence: u64) -> u64 {
    wait_rung_spacing(cadence, WAIT_RUNG_CAP)
}

/// Read a target hold and its first question on the top rung. A failed
/// attempt buys no grace on release. The daemon and `ae list` share this rule.
#[must_use]
pub fn promoted_rung(
    progress: WaitProgress,
    rung: u8,
    witness: Option<HoldWitness>,
    on_working: bool,
    cadence: u64,
) -> u8 {
    let Some(HoldWitness {
        reason: HoldReason::Target,
        open,
    }) = witness
    else {
        return rung;
    };
    match progress {
        WaitProgress::ChallengeDue {
            attempts,
            wait_age_secs,
            ..
        } if open && (attempts == 0 || (on_working && wait_age_secs < wait_hold_cap(cadence))) => {
            WAIT_RUNG_CAP
        }
        WaitProgress::Challenged { .. } if !open => WAIT_RUNG_CAP,
        _ => rung,
    }
}

/// A rung's cadence multiple: `min(2^rung, 8)`.
fn rung_multiple(rung: u8) -> u64 {
    1_u64 << rung.min(WAIT_RUNG_CAP)
}

/// The challenge spacing on `rung` (I14): `cadence × min(2^rung, 8)` — 300,
/// 600, 1200, 2400 s at the default cadence. Rung 1 is #225's two-cadence
/// spacing after a credited proof. Overflow falls back to the base cadence —
/// never shorter, never saturated.
#[must_use]
pub fn wait_rung_spacing(cadence: u64, rung: u8) -> u64 {
    cadence
        .checked_mul(OWN_WORK_AGE_CAP.max(rung_multiple(rung).saturating_add(1)))
        .and_then(|_| cadence.checked_mul(rung_multiple(rung)))
        .unwrap_or(cadence)
}

/// How long an UNCHANGED proof holds its wait challenge (#225): one cadence
/// short of the `waiting-agent` ceiling (`cadence × OWN_WORK_AGE_CAP`), so a
/// healthy unchanged wait is asked before it would read `blocked`, and a hung
/// seat still meets a challenge. Measured from the proof, renewed only by a
/// new proof. Overflow falls back to the base cadence.
#[must_use]
pub fn quiet_ceiling(cadence: u64) -> u64 {
    OWN_WORK_AGE_CAP
        .checked_sub(1)
        .and_then(|cadences| cadence.checked_mul(cadences))
        .unwrap_or(cadence)
}

/// How many idle-nudge cadences a live child task of the seat's tool defers
/// the idle wording (#283; lead ruling D3: 2 h at the default 300 s — a
/// whole `just release` ran 82 min). Measured from the task's first sighting
/// in an unbroken run, never renewed by output, events or declarations.
pub const CHILD_ACTIVITY_CAP: u64 = 24;

/// Seconds of continuously observed idle before the state reminder; zero
/// disables it. THE default: the watchdog's own `Knobs` and every reader of a
/// session with no `idle_nudge_secs` pin resolve it here, so a `waiting-agent`
/// ceiling can never be computed from two different cadences.
pub const DEFAULT_IDLE_NUDGE_SECS: u64 = 300;

/// How many multiples of `idle_nudge_secs` one outstanding item may age before
/// the deferral gives way. Generous on purpose: the waiting seat is not the
/// problem, and the ceiling exists for the seat that is.
///
/// Two consumers, one value: the own-work deferral in `watchdog_daemon`, and
/// the `waiting-agent` escalation below — both describe the case where the
/// seat's own work has itself gone wrong.
pub const OWN_WORK_AGE_CAP: u64 = 4;

/// The age ceiling for a `waiting-agent` declaration: `idle_nudge_secs *
/// OWN_WORK_AGE_CAP`, with ONE deliberate exception stated here so no doc can
/// claim a shared EFFECTIVE cap.
///
/// At `idle_nudge_secs == 0` the ceiling scales from the documented default
/// ([`DEFAULT_IDLE_NUDGE_SECS`]), i.e. 1200s — NOT the own-work deferral's
/// `0 * 4`. The two are governing different things and the divergence is
/// correct: the deferral is VACUOUS when nudging is off (there is no nudge to
/// defer), while the attention MARKER is not — zero suppresses the nudge and
/// keeps the claim, exactly as `waiting-user`/`blocked` keep claiming the
/// human at zero, and an over-age `waiting-agent` must not become a silent
/// stall. Prose that says the escalation uses "the same cap" as the deferral
/// is wrong at zero.
#[must_use]
pub fn waiting_agent_cap_secs(idle_nudge_secs: u64) -> u64 {
    let cadence = if idle_nudge_secs == 0 {
        DEFAULT_IDLE_NUDGE_SECS
    } else {
        idle_nudge_secs
    };
    cadence.saturating_mul(OWN_WORK_AGE_CAP)
}

/// The BASE `waiting-agent` ceiling on backoff `rung` (I14): `cadence × max(4,
/// 2^rung + 1)` — 1200, 1200, 1500, 2700 s at the default cadence — so a
/// healthy backed-off wait always meets its challenge one cadence before it
/// would read `blocked`. Rung 0 is exactly [`waiting_agent_cap_secs`], the
/// zero cadence included.
#[must_use]
pub fn waiting_agent_ceiling_secs(idle_nudge_secs: u64, rung: u8) -> u64 {
    let cadence = if idle_nudge_secs == 0 {
        DEFAULT_IDLE_NUDGE_SECS
    } else {
        idle_nudge_secs
    };
    cadence.saturating_mul(OWN_WORK_AGE_CAP.max(rung_multiple(rung).saturating_add(1)))
}

/// Whether a `waiting-agent` declaration of `age_secs` on rung 0 reads as
/// `blocked`: [`waiting_agent_escalated_at`] with no backoff.
#[must_use]
pub fn waiting_agent_escalated(age_secs: u64, idle_nudge_secs: u64) -> bool {
    waiting_agent_escalated_at(age_secs, idle_nudge_secs, 0)
}

/// Whether a `waiting-agent` declaration whose AWAKE age is `age_secs`, on
/// backoff `rung`, is past the BASE ceiling ([`waiting_agent_ceiling_secs`]).
///
/// PURE, and base-only: the external `overdue` marker (`session.rs`) reads it.
/// The escalation the daemon and `session::declared_reason` share is
/// [`waiting_agent_escalated_for`], which adds the working-target extension.
#[must_use]
pub fn waiting_agent_escalated_at(age_secs: u64, idle_nudge_secs: u64, rung: u8) -> bool {
    age_secs >= waiting_agent_ceiling_secs(idle_nudge_secs, rung)
}

/// How many [`waiting_agent_ceiling_secs`] a `waiting-agent` may age while
/// its direct target works (lead ruling, option C).
pub const WORKING_TARGET_CEILING_FACTOR: u64 = 3;

/// The awake seconds a working target's factor may reach. A base ceiling that
/// is already longer stays as it is: the cap never shortens a ceiling.
pub const WORKING_TARGET_CEILING_CAP_SECS: u64 = 7_200;

/// The `waiting-agent` ceiling on backoff `rung` when `on_working` says the
/// wait's direct same-session target holds a current `working` declaration
/// ([`crate::wait_on::on_current_working`]): `max(base, min(3 × base, 7200))`
/// awake seconds over [`waiting_agent_ceiling_secs`]'s base, the zero cadence
/// included. Without `on_working` it is the base ceiling.
#[must_use]
pub fn waiting_agent_ceiling_for(idle_nudge_secs: u64, rung: u8, on_working: bool) -> u64 {
    let base = waiting_agent_ceiling_secs(idle_nudge_secs, rung);
    if !on_working {
        return base;
    }
    base.max(
        base.saturating_mul(WORKING_TARGET_CEILING_FACTOR)
            .min(WORKING_TARGET_CEILING_CAP_SECS),
    )
}

/// Whether a `waiting-agent` declaration whose AWAKE age is `age_secs`, on
/// backoff `rung`, reads as `blocked`, given whether its direct target works
/// (`on_working`).
///
/// PURE, and the ONE escalation every consumer shares: the read side
/// (`session::declared_reason`) and the watchdog's verdict and challenge text
/// both ask this, so a surface can never disagree with the pane.
#[must_use]
pub fn waiting_agent_escalated_for(
    age_secs: u64,
    idle_nudge_secs: u64,
    rung: u8,
    on_working: bool,
) -> bool {
    age_secs >= waiting_agent_ceiling_for(idle_nudge_secs, rung, on_working)
}

/// The watchdog's journal record of a host suspension (I15): the wall clock
/// ran on while the monotonic clock stood still. Actor `watchdog`, no target,
/// `ts` the wake cycle, summary [`suspended_summary`].
pub const HOST_SUSPENDED_ACTION: &str = "host-suspended";

/// The longest suspension one record may claim: thirty days. A larger value is
/// hostile or corrupt and subtracts nothing.
const SUSPENDED_CAP_SECS: u64 = 30 * 24 * 60 * 60;

/// One cycle's two clock readings: the wall epoch and the monotonic instant,
/// which stands still while the host sleeps (`CLOCK_UPTIME_RAW` on Apple,
/// `CLOCK_MONOTONIC` on Linux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CycleClock {
    /// Wall-clock epoch seconds.
    pub wall: i64,
    /// The monotonic instant.
    pub mono: std::time::Instant,
}

/// A detected suspension: the slept seconds and the two clock advances they
/// were derived from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Suspended {
    /// `wall_secs − mono_secs`.
    pub secs: u64,
    /// The wall clock's advance between the two cycles.
    pub wall_secs: u64,
    /// The monotonic clock's advance between the two cycles.
    pub mono_secs: u64,
}

/// The suspension between two cycle readings, or `None`: the wall clock ran
/// at least `3 × interval_secs` (inclusive) further than the monotonic one. A
/// stalled watchdog advances both clocks and records nothing; a wall clock
/// stepped back records nothing.
#[must_use]
pub fn host_suspended(prev: CycleClock, now: CycleClock, interval_secs: u64) -> Option<Suspended> {
    let wall_secs = u64::try_from(now.wall.saturating_sub(prev.wall)).ok()?;
    let mono_secs = now.mono.saturating_duration_since(prev.mono).as_secs();
    let secs = wall_secs.checked_sub(mono_secs)?;
    (secs >= interval_secs.saturating_mul(3).max(1)).then_some(Suspended {
        secs,
        wall_secs,
        mono_secs,
    })
}

/// The verdict cycles a detected suspension holds every delivery: the cycle
/// that detects it, which may run in a dark wake, and the one stable cycle
/// after it (#238).
pub const SETTLE_CYCLES: u8 = 2;

/// The wake settle (#238): the held cycles left, this one included, given the
/// previous count and this cycle's detection. A suspension re-arms the whole
/// hold; a cycle without one spends one held cycle. This cycle holds every
/// delivery while the answer is above zero.
#[must_use]
pub const fn settle(prev: u8, gap: Option<Suspended>) -> u8 {
    if gap.is_some() {
        SETTLE_CYCLES
    } else {
        prev.saturating_sub(1)
    }
}

/// A suspension's journal summary: the slept seconds first, then the two clock
/// readings it rests on. It states what was measured, never a cause.
#[must_use]
pub fn suspended_summary(found: Suspended) -> String {
    format!(
        "suspended {}s: wall clock +{}s, monotonic clock +{}s",
        found.secs, found.wall_secs, found.mono_secs
    )
}

/// The slept seconds a `host-suspended` summary claims: ASCII digits between
/// `suspended ` and `s:`, at most [`SUSPENDED_CAP_SECS`]; anything else is
/// `None`.
fn suspended_secs(summary: &str) -> Option<u64> {
    let digits = summary.strip_prefix("suspended ")?.split_once("s:")?.0;
    if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<u64>()
        .ok()
        .filter(|secs| *secs <= SUSPENDED_CAP_SECS)
}

/// The host suspensions the journal records, as merged wall-clock spans
/// `[wake − secs, wake]`. Hostile records subtract nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Suspensions {
    spans: Vec<(i64, i64)>,
}

impl Suspensions {
    /// Every watchdog `host-suspended` record of `events`, merged.
    #[must_use]
    pub fn read(events: &[Event]) -> Self {
        let mut spans: Vec<(i64, i64)> = events
            .iter()
            .filter(|event| event.actor == WATCHDOG_ACTOR && event.action == HOST_SUSPENDED_ACTION)
            .filter_map(|event| {
                let secs = suspended_secs(event.summary.as_deref()?)?;
                let end = event.ts.epoch();
                Some((end.saturating_sub_unsigned(secs), end))
            })
            .collect();
        spans.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(spans.len());
        for (start, end) in spans {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        Self { spans: merged }
    }

    /// The seconds from `from` to `now` the host was awake: the wall age minus
    /// every recorded suspension inside it. A clock behind reads zero.
    #[must_use]
    pub fn awake_secs(&self, from: i64, now: i64) -> u64 {
        if now <= from {
            return 0;
        }
        let wall = now.abs_diff(from);
        let slept = self
            .spans
            .iter()
            .map(|&(start, end)| {
                let (start, end) = (start.max(from), end.min(now));
                if end > start { end.abs_diff(start) } else { 0 }
            })
            .fold(0_u64, u64::saturating_add);
        wall.saturating_sub(slept)
    }
}

/// Whether the next wait challenge to this seat should quote the session goal
/// (I14): the seat has not seen the goal since it last changed. Folded in
/// APPEND order: a `goal` record makes it owed, a delivered `wait-challenge`
/// of this launch to this seat marks it seen; an unconfirmed paste is not
/// seen. The first challenge of a launch quotes it.
#[must_use]
pub fn wait_goal_owed(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    launch: Option<&str>,
) -> bool {
    events.iter().fold(true, |owed, event| {
        if event.action == crate::goal::KEY {
            true
        } else if event.actor == WATCHDOG_ACTOR
            && event.action == WAIT_CHALLENGE_ACTION
            && event_is_addressed_to(event, session, slot, agent)
            && launch_matches(event, launch)
            && !crate::tracked::summary_is_unconfirmed(event.summary.as_deref())
        {
            false
        } else {
            owed
        }
    })
}

/// The declaration's identity — `action|ts|ref|actor|summary`, so a
/// same-second re-declaration is a new one.
#[must_use]
pub fn declaration_key(event: &Event) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        event.action,
        event.ts,
        event.reference.as_deref().unwrap_or(""),
        event.actor,
        event.summary.as_deref().unwrap_or("")
    )
}

// ---------------------------------------------------------------------------
// The orchestrator (meta-agent) changed-overview cadence.

/// Keep fleet overviews out of a seat that just declared active human work.
/// A finite hold protects the instruction without letting a stuck declaration
/// starve the human forever.
pub const OVERVIEW_HOLD_WHILE_WORKING_SECS: u64 = 600;

/// Minimum spacing when only routine overview changes are pending.
const CHURN_SPACING_SECS: u64 = 1800;

/// The orchestrator sweep tunables, with their defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepKnobs {
    /// Minimum seconds between changed-overview prompts.
    pub sweep_secs: u64,
    /// How soon an UNDELIVERED prompt is retried instead of burning a whole
    /// cadence window.
    pub retry_secs: u64,
    /// How many FAST retries are allowed before the branch falls back to the
    /// normal cadence and escalates once.
    pub retry_max: u32,
}

impl Default for SweepKnobs {
    fn default() -> Self {
        Self {
            sweep_secs: 300,
            retry_secs: 30,
            retry_max: 6,
        }
    }
}

impl SweepKnobs {
    /// Whether the sweep branch runs at all.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.sweep_secs > 0
    }

    /// The overview acknowledgement window: `SWEEP_SECS * 2 + 60`.
    #[must_use]
    pub const fn wedge_secs(&self) -> u64 {
        self.sweep_secs.saturating_mul(2).saturating_add(60)
    }
}

/// Seconds ELAPSED from `then` to `now`, clamped at zero.
fn secs_between(now: SystemTime, then: SystemTime) -> u64 {
    now.duration_since(then).map_or(0, |d| d.as_secs())
}

/// `now` moved `secs` into the past.
fn back_date(now: SystemTime, secs: u64) -> SystemTime {
    now.checked_sub(Duration::from_secs(secs))
        .unwrap_or(UNIX_EPOCH)
}

/// The roster slot the orchestrator cadence belongs to.
pub const MAIN_SLOT: &str = "main";

/// Whether this pane is the one the overview cadence applies to, keyed by SLOT
/// rather than by display name.
#[must_use]
pub fn is_sweep_target(meta_agent: bool, slot: &str) -> bool {
    meta_agent && slot == MAIN_SLOT
}

/// What the orchestrator's row shows this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepVerdict {
    /// The main acknowledged the latest batch by declaration or idle frame.
    MetaSweeping,
    /// A delivered overview passed the grace window without acknowledgement.
    MetaWedged,
    /// No overview yet, or its acknowledgement is still inside the grace.
    MetaStarting,
}

impl SweepVerdict {
    /// The glyph the roster bar publishes for this verdict.
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::MetaSweeping => "👁",
            Self::MetaWedged => "◌",
            Self::MetaStarting => "·",
        }
    }
}

/// Which missing overview acknowledgement the wedge alert is reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WedgeDetail {
    /// The seat has acknowledged before, but not since the oldest outstanding
    /// delivery.
    Stalled {
        /// Seconds since the oldest unacknowledged overview landed.
        age_secs: u64,
    },
    /// No `done` event exists despite one or more delivered overviews.
    Never {
        /// Delivered overviews since this daemon started, at least one.
        deliveries: u32,
    },
}

/// An alert the sweep branch raises or clears, as a TRANSITION rather than as
/// prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepAlert {
    /// Live but not acknowledging delivered overviews.
    RaiseWedge(WedgeDetail),
    /// A `state done` acknowledgement landed.
    ClearWedge,
    /// The main returned to idle after a verified submit.
    ClearTurn,
    /// Sweep prompts stopped landing altogether.
    RaiseUnreachable {
        /// Consecutive undelivered prompts at the moment of escalation.
        undelivered: u32,
    },
    /// A prompt landed again.
    ClearUnreachable,
}

impl SweepAlert {
    /// The event action this transition appends.
    #[must_use]
    pub const fn action(self) -> &'static str {
        match self {
            Self::RaiseWedge(_) | Self::RaiseUnreachable { .. } => "alert",
            Self::ClearWedge | Self::ClearTurn | Self::ClearUnreachable => "alert-cleared",
        }
    }

    /// The summary text, from the branch that emits it.
    #[must_use]
    pub fn summary(self) -> String {
        match self {
            Self::RaiseWedge(WedgeDetail::Stalled { age_secs }) => format!(
                "meta-agent not acknowledging overviews — oldest outstanding overview \
                 unacknowledged for {}m (may be stuck)",
                age_secs / 60
            ),
            Self::RaiseWedge(WedgeDetail::Never { deliveries }) => format!(
                "meta-agent not acknowledging overviews — {deliveries} delivered, zero done \
                 events (may be stuck)"
            ),
            Self::ClearTurn => "meta-agent took a turn after the latest overview".to_owned(),
            Self::ClearWedge => {
                "meta-agent acknowledging overviews again (done received)".to_owned()
            }
            Self::RaiseUnreachable { undelivered } => format!(
                "meta-agent unreachable — {undelivered} sweep nudges undelivered (not sweeping)"
            ),
            Self::ClearUnreachable => {
                "meta-agent reachable again (sweep nudge delivered)".to_owned()
            }
        }
    }

    /// The `display-message` line for the human, or `None` when the transition
    /// is log-only.
    #[must_use]
    pub const fn notify(self) -> Option<&'static str> {
        match self {
            Self::RaiseWedge(_) => Some("(meta-agent) not acknowledging overviews — may be stuck"),
            Self::RaiseUnreachable { .. } => {
                Some("(meta-agent) unreachable — sweep nudges undelivered")
            }
            Self::ClearWedge | Self::ClearTurn | Self::ClearUnreachable => None,
        }
    }
}

/// Something the loop must DO for the orchestrator this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepEffect {
    /// Deliver one sweep prompt through the session's own `send` helper, then
    /// report the outcome to [`record_sweep`]. A desk-stale line due in the
    /// same cycle rides in this turn.
    FireSweepNudge,
    /// Raise or clear one alert.
    Alert(SweepAlert),
    /// ONCE per daemon lifetime, on the first acknowledged overview with no
    /// latched wedge: read the DURABLE event log and, if it still shows an
    /// active alert for this agent, report the observed acknowledgement.
    ReconcileWedge,
}

/// Only a reply that shortened the wait starts the relay hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SweepWake {
    /// Ordinary spacing or a change to the owner's needs.
    #[default]
    Ordinary,
    /// An unread relay reply brought this turn forward.
    EarlyReply,
}

/// What the orchestrator pane carries from cycle to cycle, gathered into one
/// value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepState {
    /// When the cadence was last satisfied.
    pub last_sweep: Option<SystemTime>,
    /// Why this cycle booked its overview.
    pub wake: SweepWake,
    /// The oldest outstanding delivery fixes the deadline for the batch.
    pub outstanding_since: Option<SystemTime>,
    /// When the latest overview landed, the acknowledgement boundary.
    pub last_delivered: Option<SystemTime>,
    /// Successful deliveries in the outstanding batch.
    pub unacknowledged_deliveries: u32,
    /// Consecutive undelivered prompts.
    pub fails: u32,
    /// The wedge alert is raised once per wedge, not once per cycle.
    pub wedge_alerted: bool,
    /// The unreachable alert is raised once per unreachable run.
    pub unreachable_alerted: bool,
    /// Whether the once-per-lifetime durable reconcile has been offered.
    pub reconciled: bool,
}

/// What the cycle observed about the orchestrator and its durable checkpoint.
#[allow(
    clippy::struct_excessive_bools,
    reason = "one independent reading per cycle fact (overview changed, NEEDS YOU changed, turn running, desk stale): no two form a state machine"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepObservation {
    /// Wall clock for this cycle.
    pub now: SystemTime,
    /// Newest `state done` event by the orchestrator main, if one exists.
    pub last_done: Option<SystemTime>,
    /// The delivery whose turn ended, if proved by the checkpoint.
    pub turn_for: Option<SystemTime>,
    /// When the orchestrator main's current `working` declaration landed.
    pub working_since: Option<SystemTime>,
    /// Whether the newly rendered overview differs from the last one that
    /// landed in the orchestrator pane.
    pub overview_changed: bool,
    /// Whether the overview's `NEEDS YOU` set differs from the last delivered
    /// one: such a change is due at once, without the minimum spacing.
    pub needs_changed: bool,
    /// Whether a new relay reply is outside the early wake hold.
    pub reply_due: bool,
    /// Whether the main seat's harness reads a running turn: an overview
    /// waits for the turn's boundary instead of joining the harness's queue.
    pub turn_running: bool,
    /// Oldest unacknowledged delivery recovered from durable state.
    pub persisted_outstanding_since: Option<SystemTime>,
    /// Latest delivered overview recovered for durable minimum spacing.
    pub persisted_last_delivery: Option<SystemTime>,
    /// Whether a relevant fleet change is newer than an old, valid desk and
    /// past the positions the last claimed desk tick consumed.
    pub desk_stale: bool,
    /// The latest claimed desk-stale tick: spacing only, never the
    /// acknowledgement boundary.
    pub persisted_desk_tick: Option<SystemTime>,
    /// Whether the overview's change is churn alone: nothing in it needs the
    /// seat now, so it can ride in a later turn.
    pub churn_only: bool,
    /// Whether the change only says that seats left `done`: it rides in a turn
    /// that something else makes due and never makes one due itself.
    pub left_done_only: bool,
}

impl SweepObservation {
    /// Prefer the explicit acknowledgement if both signs are present.
    pub(crate) fn clearance(&self, delivery: SystemTime) -> Option<SweepAlert> {
        if self.last_done.is_some_and(|done| done >= delivery) {
            Some(SweepAlert::ClearWedge)
        } else {
            (self.turn_for == Some(delivery)).then_some(SweepAlert::ClearTurn)
        }
    }

    /// Start an observation from the seat's newest `state done` event.
    #[must_use]
    pub const fn new(now: SystemTime, last_done: Option<SystemTime>) -> Self {
        Self {
            now,
            last_done,
            turn_for: None,
            working_since: None,
            overview_changed: true,
            needs_changed: false,
            reply_due: false,
            turn_running: false,
            persisted_outstanding_since: None,
            persisted_last_delivery: None,
            desk_stale: false,
            persisted_desk_tick: None,
            churn_only: false,
            left_done_only: false,
        }
    }

    /// Add the desk-stale reading and the latest claimed tick.
    #[must_use]
    pub const fn with_desk(mut self, stale: bool, last_tick: Option<SystemTime>) -> Self {
        self.desk_stale = stale;
        self.persisted_desk_tick = last_tick;
        self
    }

    /// Add the change gate and durable cadence checkpoint used by the fleet
    /// overview. The plain constructor keeps the original always-changed
    /// behaviour for callers that do not render one.
    #[must_use]
    pub const fn with_overview(
        mut self,
        changed: bool,
        persisted_outstanding_since: Option<SystemTime>,
        persisted_last_delivery: Option<SystemTime>,
    ) -> Self {
        self.overview_changed = changed;
        self.persisted_outstanding_since = persisted_outstanding_since;
        self.persisted_last_delivery = persisted_last_delivery;
        self
    }

    /// Add whether the `NEEDS YOU` set changed since the last delivery.
    #[must_use]
    pub const fn with_needs_changed(mut self, changed: bool) -> Self {
        self.needs_changed = changed;
        self
    }

    /// Add a fresh relay reply outside the hold.
    #[must_use]
    pub const fn with_reply_due(mut self, due: bool) -> Self {
        self.reply_due = due;
        self
    }

    /// Add whether the overview's change is churn alone.
    #[must_use]
    pub const fn with_churn_only(mut self, churn: bool) -> Self {
        self.churn_only = churn;
        self
    }

    /// Add whether the change only says that seats left `done`.
    #[must_use]
    pub const fn with_left_done_only(mut self, left: bool) -> Self {
        self.left_done_only = left;
        self
    }

    /// Add whether the main seat's harness reads a running turn.
    #[must_use]
    pub const fn with_turn_running(mut self, running: bool) -> Self {
        self.turn_running = running;
        self
    }

    /// Add the active-human-work hold recovered from the main seat's newest
    /// declaration. `None` means its current declaration is not `working`.
    #[must_use]
    pub const fn with_working_since(mut self, working_since: Option<SystemTime>) -> Self {
        self.working_since = working_since;
        self
    }
}

/// The result of one sweep cycle's accounting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepAccounting {
    /// The state to carry into the next cycle — or into [`record_sweep`] first,
    /// when the effects contain [`SweepEffect::FireSweepNudge`].
    pub next: SweepState,
    /// What the loop must do, in order.
    pub effects: Vec<SweepEffect>,
    /// The glyph verdict for the status line.
    pub verdict: SweepVerdict,
}

/// Account for the orchestrator main in one cycle, and the only place any of it
/// is decided.
#[must_use]
pub fn sweep_step(
    prior: &SweepState,
    seen: &SweepObservation,
    knobs: &SweepKnobs,
) -> Option<SweepAccounting> {
    if !knobs.enabled() {
        return None; // Not this branch at all.
    }
    let mut next = *prior;
    let mut effects = Vec::new();

    // 1. Repeated deliveries retain the oldest deadline. At equality the
    //    grace window is still open, even on a restart.
    let outstanding_since = match (prior.outstanding_since, seen.persisted_outstanding_since) {
        (Some(memory), Some(persisted)) => Some(memory.min(persisted)),
        (memory, persisted) => memory.or(persisted),
    };
    next.outstanding_since = outstanding_since;
    let recovered_last_delivered = match (prior.last_delivered, seen.persisted_last_delivery) {
        (Some(memory), Some(persisted)) => Some(memory.max(persisted)),
        (memory, persisted) => memory.or(persisted),
    };
    let last_delivered = match (recovered_last_delivered, outstanding_since) {
        (Some(latest), Some(oldest)) => Some(latest.max(oldest)),
        (latest, oldest) => latest.or(oldest),
    };
    next.last_delivered = last_delivered;
    let clear = last_delivered.and_then(|delivery| seen.clearance(delivery));
    let acknowledged = outstanding_since.is_some() && clear.is_some();
    let grace_secs = outstanding_since.map(|at| secs_between(seen.now, at));
    let verdict = match (outstanding_since, acknowledged, grace_secs) {
        (Some(_), true, _) => SweepVerdict::MetaSweeping,
        (Some(_), false, Some(elapsed)) if elapsed > knobs.wedge_secs() => SweepVerdict::MetaWedged,
        _ => SweepVerdict::MetaStarting,
    };
    if acknowledged {
        next.outstanding_since = None;
        next.unacknowledged_deliveries = 0;
    } else if outstanding_since.is_some() && next.unacknowledged_deliveries == 0 {
        // A persisted delivery survived a daemon restart; its in-memory count
        // did not, but the durable timestamp proves there was at least one.
        next.unacknowledged_deliveries = 1;
    }

    // 2.
    match verdict {
        SweepVerdict::MetaSweeping => {
            if let Some(alert) = clear.filter(|_| prior.wedge_alerted) {
                next.wedge_alerted = false;
                next.reconciled = true;
                effects.push(SweepEffect::Alert(alert));
            } else if !prior.reconciled {
                next.reconciled = true;
                effects.push(SweepEffect::ReconcileWedge);
            }
        }
        SweepVerdict::MetaWedged => {
            if !prior.wedge_alerted {
                next.wedge_alerted = true;
                let detail = match seen.last_done {
                    Some(_) => WedgeDetail::Stalled {
                        age_secs: grace_secs.unwrap_or(0),
                    },
                    None => WedgeDetail::Never {
                        deliveries: next.unacknowledged_deliveries,
                    },
                };
                effects.push(SweepEffect::Alert(SweepAlert::RaiseWedge(detail)));
            }
        }
        SweepVerdict::MetaStarting => {}
    }

    // 3.
    // The retired standalone desk tick still counts. A changed `NEEDS YOU` set is
    // due at once. A desk edge alone is never due: its line rides the next
    // overview that is.
    let last_sweep = [
        prior.last_sweep,
        seen.persisted_last_delivery,
        seen.persisted_desk_tick,
    ]
    .into_iter()
    .flatten()
    .max();
    // Keep the retry clock and any outstanding delivery on ordinary spacing.
    let settled = next.fails == 0 && next.outstanding_since.is_none();
    let spacing = if settled && seen.left_done_only {
        u64::MAX
    } else if settled && seen.churn_only {
        knobs.sweep_secs.max(CHURN_SPACING_SECS)
    } else {
        knobs.sweep_secs
    };
    let due =
        seen.needs_changed || last_sweep.is_none_or(|at| secs_between(seen.now, at) >= spacing);
    let holding_for_work = seen
        .working_since
        .is_some_and(|at| secs_between(seen.now, at) < OVERVIEW_HOLD_WHILE_WORKING_SECS);
    let early = !due && seen.reply_due && next.fails == 0;
    next.wake = SweepWake::Ordinary;
    if (due || early) && !holding_for_work && !seen.turn_running {
        // A held overview is not an attempted delivery: no booking, hash or
        // spacing clock advances, so the next cycle sees the same change.
        if seen.overview_changed {
            if early {
                next.wake = SweepWake::EarlyReply;
            }
            effects.push(SweepEffect::FireSweepNudge);
        }
    }

    Some(SweepAccounting {
        next,
        effects,
        verdict,
    })
}

/// Book a sweep prompt's outcome.
pub fn record_sweep(
    state: &mut SweepState,
    delivered: bool,
    settled_now: SystemTime,
    knobs: &SweepKnobs,
) -> Vec<SweepEffect> {
    if delivered {
        state.fails = 0;
        state.last_sweep = Some(settled_now);
        state.last_delivered = Some(settled_now);
        if state.outstanding_since.is_none() {
            state.outstanding_since = Some(settled_now);
            state.unacknowledged_deliveries = 1;
        } else {
            state.unacknowledged_deliveries = state.unacknowledged_deliveries.saturating_add(1);
        }
        if !state.unreachable_alerted {
            return Vec::new();
        }
        state.unreachable_alerted = false;
        // The latch drops either way; only the EVENT is conditional.
        if state.wedge_alerted {
            return Vec::new();
        }
        return vec![SweepEffect::Alert(SweepAlert::ClearUnreachable)];
    }

    state.fails = state.fails.saturating_add(1);
    if state.fails <= knobs.retry_max {
        // Don't consume the cadence slot — make the retry due `retry` seconds
        // after THIS failure, by back-dating the cadence rather than by
        // carrying a second schedule.
        let hastened_by = knobs.sweep_secs.saturating_sub(knobs.retry_secs);
        state.last_sweep = Some(back_date(settled_now, hastened_by));
        return Vec::new();
    }

    // Bounded.
    state.last_sweep = Some(settled_now);
    if state.unreachable_alerted {
        return Vec::new();
    }
    state.unreachable_alerted = true;
    vec![SweepEffect::Alert(SweepAlert::RaiseUnreachable {
        undelivered: state.fails,
    })]
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::WaitState::{Blocked, WaitingAgent};
    use super::{
        CLAUDE_LIMIT, CLAUDE_TRANSIENT, CODEX_LIMIT, CODEX_TRANSIENT, DEFAULT_IDLE_NUDGE_SECS,
        DoneProgress, Episode, MUSE_LIMIT, NUDGE_IDLE_PREFIX, NUDGE_SENTENCE, NUDGE_TAIL,
        NUDGE_WAITING_CLOSE, NUDGE_WAITING_OPEN, OVERVIEW_HOLD_WHILE_WORKING_SECS,
        OWN_WORK_AGE_CAP, Phase, QuietKind, Step, SweepAlert, SweepEffect, SweepKnobs,
        SweepObservation, SweepState, SweepVerdict, Throttle, WaitEpisode, WaitProgress, WaitState,
        WedgeDetail, classify_dead, declaration_current, declaration_key, done_progress, done_step,
        indented, is_echo, is_sweep_target, latest_relevant_event, launch_matches, limit_notice,
        quiet_filter, quiet_hash, quiet_reason, raw_nudge, record_sweep, shows_throttle,
        stale_composite, submit_hdr, sweep_step, throttle_class, wait_progress, wait_step,
        waiting_agent_cap_secs, waiting_agent_escalated,
    };
    use crate::events::Event;
    use crate::procs::Descendancy;
    use crate::time::Timestamp;

    /// Build an event through the TYPED reader, so these tests exercise the same
    /// parse the daemon will.
    fn event(line: &str) -> Event {
        Event::parse_line(line).expect("the specimen is a well-formed event")
    }

    /// The `host-suspended` parse edges: the thirty-day cap is inclusive, a
    /// zero-padded value of twenty digits still reads and one of twenty-one
    /// does not, and a sign is not an ASCII digit even though `u64::from_str`
    /// would take it.
    #[test]
    fn suspended_secs_honours_the_cap_the_width_and_digits_only() {
        use super::{SUSPENDED_CAP_SECS, suspended_secs};
        assert_eq!(SUSPENDED_CAP_SECS, 2_592_000, "thirty days");
        assert_eq!(
            suspended_secs("suspended 2592000s: x"),
            Some(2_592_000),
            "the cap itself is accepted"
        );
        assert_eq!(suspended_secs("suspended 2592001s: x"), None);
        assert_eq!(
            suspended_secs("suspended 00000000000000000060s: x"),
            Some(60),
            "twenty digits"
        );
        assert_eq!(
            suspended_secs("suspended 000000000000000000060s: x"),
            None,
            "twenty-one digits"
        );
        assert_eq!(suspended_secs("suspended +5s: x"), None, "a sign");
        assert_eq!(suspended_secs("suspended 5s: x"), Some(5));
    }

    #[test]
    fn dead_requires_a_shell_foreground_and_a_proven_absent_agent() {
        // The whole point of the two-part guard: a shell wrapper with the agent
        // running underneath is ALIVE, not dead.
        assert!(
            classify_dead("bash", Descendancy::Absent),
            "shell + a good snapshot showing nothing under it = dead"
        );
        assert!(
            !classify_dead("bash", Descendancy::Present),
            "shell BUT agent underneath = alive"
        );
        assert!(
            !classify_dead("claude", Descendancy::Absent),
            "a real agent foreground = alive"
        );
        assert!(
            !classify_dead("claude", Descendancy::Present),
            "agent foreground and a descendant = alive"
        );
        assert!(
            classify_dead("", Descendancy::Absent),
            "an empty foreground with nothing under it = dead"
        );
    }

    #[test]
    fn an_unusable_snapshot_never_classifies_an_agent_dead() {
        // An unusable ps snapshot is not evidence of absence: a probe that
        // FAILED must never read the same as one that ran and found nothing.
        for foreground in ["bash", "zsh", "fish", "sh", "dash", "", "claude", "codex"] {
            assert!(
                !classify_dead(foreground, Descendancy::Unknown),
                "{foreground:?} + an unusable ps snapshot must not read as dead"
            );
        }
    }

    #[test]
    fn stale_is_what_is_left_when_every_earlier_branch_declines() {
        // Not quiet, not throttled, pane unchanged, and both ages past the window.
        assert!(stale_composite(true, 900, 900, 900, false, false));
        assert!(stale_composite(true, 4000, 3600, 900, false, false));
    }

    #[test]
    fn the_stale_boundary_is_bash_strict_less_than() {
        // `age < STALE_SECS` skips, so equality falls through and IS stale.
        assert!(
            stale_composite(true, 900, 900, 900, false, false),
            "age == stale_secs is stale"
        );
        assert!(
            !stale_composite(true, 899, 900, 900, false, false),
            "a recently visible pane (branch 5) is not stale"
        );
        assert!(
            !stale_composite(true, 900, 899, 900, false, false),
            "recent ae activity (branch 6) is not stale"
        );
    }

    #[test]
    fn quiet_throttled_or_a_moving_pane_each_force_not_stale() {
        assert!(
            !stale_composite(true, 900, 900, 900, true, false),
            "a held quiet state was already skipped at branch 2"
        );
        assert!(
            !stale_composite(true, 900, 900, 900, false, true),
            "throttling is upstream's fault — branch 3"
        );
        assert!(
            !stale_composite(false, 900, 900, 900, false, false),
            "a changed pane hash is activity — branch 4"
        );
    }

    #[test]
    fn only_the_agents_own_declaration_is_a_quiet_state() {
        let agent = "opus5:builder";
        // The owner selects and carries the verdict; the classifier consumes it.
        let classify = |line: &str| {
            let events = log(&[line]);
            let found = latest_relevant_event(&events, "aerewrite", "main", agent)?;
            assert!(found.is_own, "{line:?} is the seat's own record");
            quiet_reason(&found)
        };
        assert_eq!(
            classify(
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"done","summary":"shipped"}"#
            ),
            Some(QuietKind::Done)
        );
        assert_eq!(
            classify(
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-user","summary":"needs review"}"#
            ),
            Some(QuietKind::WaitingUser)
        );
        assert_eq!(
            classify(
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-agent","summary":"waiting on colead's re-review"}"#
            ),
            Some(QuietKind::WaitingAgent),
            "the fifth state is quiet while fresh (R2)"
        );
        assert_eq!(
            classify(
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"waiting on CI"}"#
            ),
            Some(QuietKind::Blocked)
        );
        // A bare `action = done` record with no ref maps to Done.
        assert_eq!(
            classify(r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"done"}"#),
            Some(QuietKind::Done)
        );
    }

    #[test]
    fn news_from_anyone_else_ends_a_quiet_state() {
        let agent = "opus5:builder";
        // An inbound message TARGETING the agent is the newest relevant event,
        // the owner selects it with `is_own: false`, and the classifier yields.
        let inbound = r#"{"ts":"2026-08-29T04:01:00Z","actor":"fable5:lead","action":"send","target":"opus5:builder","summary":"review please"}"#;
        let events = log(&[inbound]);
        let found = latest_relevant_event(&events, "aerewrite", "main", agent)
            .expect("an addressed record is relevant");
        assert!(!found.is_own, "its actor is somebody else");
        assert_eq!(quiet_reason(&found), None);
        // Even an inbound event that would otherwise LOOK like a declaration.
        let inbound_state = r#"{"ts":"2026-08-29T04:01:00Z","actor":"fable5:lead","action":"state","ref":"done","target":"opus5:builder"}"#;
        let events = log(&[inbound_state]);
        let found = latest_relevant_event(&events, "aerewrite", "main", agent)
            .expect("addressed state record");
        assert!(!found.is_own);
        assert_eq!(quiet_reason(&found), None);
    }

    #[test]
    fn working_and_a_refless_state_declare_no_quiet_state() {
        let agent = "opus5:builder";
        let classify = |line: &str| {
            let events = log(&[line]);
            let found = latest_relevant_event(&events, "aerewrite", "main", agent)?;
            quiet_reason(&found)
        };
        assert_eq!(
            classify(
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"working","summary":"on it"}"#
            ),
            None
        );
        assert_eq!(
            classify(r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state"}"#),
            None,
            "declared nothing"
        );
        assert_eq!(
            classify(
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"memo","ref":"arch"}"#
            ),
            None
        );
    }

    #[test]
    fn a_nudge_walked_past_clears_done_and_nothing_else() {
        let agent = "opus5:builder";
        let done = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"done","summary":"shipped"}"#;
        let nudge = r#"{"ts":"2026-08-29T04:00:01Z","actor":"watchdog","action":"nudge","target":"opus5:builder"}"#;

        // Without a nudge, done is a quiet hold.
        let events = log(&[done]);
        let found = latest_relevant_event(&events, "aerewrite", "main", agent)
            .expect("the declaration is relevant");
        assert_eq!(quiet_reason(&found), Some(QuietKind::Done));

        // With one, the walk steps past it and the verdict carries that fact.
        let classify = |line: &str| {
            let events = log(&[line, nudge]);
            let found = latest_relevant_event(&events, "aerewrite", "main", agent)
                .expect("the declaration is under the nudge");
            assert!(found.is_own && found.looked_past_nudge);
            quiet_reason(&found)
        };
        assert_eq!(
            classify(done),
            None,
            "done is honoured until a newer MESSAGE arrives, and a nudge is one"
        );
        // The look-past is scoped to the states it exists for: they are pane
        // holds, and a nudge must not break them.
        for (line, kind) in [
            (
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-user"}"#,
                QuietKind::WaitingUser,
            ),
            (
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-agent"}"#,
                QuietKind::WaitingAgent,
            ),
            (
                r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"dep"}"#,
                QuietKind::Blocked,
            ),
        ] {
            assert_eq!(classify(line), Some(kind));
        }
    }

    /// Seconds past 04:00:00 on the shared test day.
    fn at_secs(secs: u32) -> Timestamp {
        let (minutes, seconds) = (secs / 60, secs % 60);
        Timestamp::parse(&format!("2026-08-29T04:{minutes:02}:{seconds:02}Z")).expect("test time")
    }

    #[test]
    fn an_episode_opens_empty_and_keeps_the_first_delivered_challenge() {
        let mut episode = Episode::open(at_secs(0));
        assert_eq!(
            (
                episode.confirmations,
                episode.anchor,
                episode.outstanding,
                episode.attempts
            ),
            (0, at_secs(0), None, 0)
        );
        episode.deliver(at_secs(10));
        episode.deliver(at_secs(20));
        assert_eq!(
            episode.outstanding,
            Some(at_secs(10)),
            "the first delivered challenge is the one awaiting proof"
        );
    }

    #[test]
    fn a_credited_proof_reanchors_clears_the_challenge_and_keeps_the_attempts() {
        let mut episode = Episode::open(at_secs(0));
        episode.attempt();
        episode.deliver(at_secs(10));
        episode.credit(at_secs(30));
        assert_eq!(
            (
                episode.confirmations,
                episode.anchor,
                episode.outstanding,
                episode.attempts
            ),
            (1, at_secs(30), None, 1)
        );
        episode.attempts = u32::MAX;
        episode.confirmations = u8::MAX;
        episode.attempt();
        episode.credit(at_secs(40));
        assert_eq!(
            (episode.confirmations, episode.attempts),
            (u8::MAX, u32::MAX),
            "both counters saturate"
        );
    }

    #[test]
    fn an_episode_phase_is_due_at_its_spacing_and_lapses_a_cadence_after_its_challenge() {
        let open = Episode::open(at_secs(0));
        assert_eq!(
            open.phase(at_secs(119), 60, 120, &super::Suspensions::default()),
            Phase::Provisional
        );
        assert_eq!(
            open.phase(at_secs(120), 60, 120, &super::Suspensions::default()),
            Phase::ChallengeDue { age: 120 }
        );
        let mut challenged = open;
        challenged.deliver(at_secs(200));
        assert_eq!(
            challenged.phase(at_secs(259), 60, 60, &super::Suspensions::default()),
            Phase::Challenged,
            "an outstanding challenge outranks an anchor past its due age"
        );
        assert_eq!(
            challenged.phase(at_secs(260), 60, 60, &super::Suspensions::default()),
            Phase::Lapsed
        );
        assert_eq!(
            challenged.phase(at_secs(100), 60, 60, &super::Suspensions::default()),
            Phase::Challenged,
            "a clock behind the challenge reads as age zero, never as lapsed"
        );
        let later = Episode::open(at_secs(300));
        assert_eq!(
            later.phase(at_secs(0), 60, 60, &super::Suspensions::default()),
            Phase::Provisional,
            "a clock behind the anchor reads as age zero, never as due"
        );
    }

    #[test]
    fn a_challenge_footprint_matches_the_launch_witness_or_none_without_one() {
        let with_ref = event(
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"watchdog","action":"done-challenge","ref":"launch-1"}"#,
        );
        let refless =
            event(r#"{"ts":"2026-08-29T04:00:00Z","actor":"watchdog","action":"done-challenge"}"#);
        assert!(launch_matches(&with_ref, Some("launch-1")));
        assert!(!launch_matches(&with_ref, Some("launch-2")));
        assert!(!launch_matches(&with_ref, None));
        assert!(launch_matches(&refless, None));
        assert!(!launch_matches(&refless, Some("launch-1")));
    }

    /// One record for the step tables: `reference` and `summary` optional.
    fn step_record(actor: &str, action: &str, reference: &str, summary: &str) -> Event {
        let optional = |key: &str, value: &str| {
            if value.is_empty() {
                String::new()
            } else {
                format!(r#","{key}":"{value}""#)
            }
        };
        let (reference, summary) = (optional("ref", reference), optional("summary", summary));
        event(&format!(
            r#"{{"ts":"2026-08-29T04:00:00Z","actor":"{actor}","action":"{action}"{reference}{summary}}}"#
        ))
    }

    #[test]
    fn d4_refusals_belong_to_one_death_even_for_a_worker_named_watchdog() {
        let recorded = |name, next: Option<Event>| {
            let mut first = step_record("watchdog", "delivery-abandoned", name, "refused");
            first.target = Some("parent".to_owned());
            let mut rows = vec![first];
            rows.extend(next);
            super::refusal_recorded(&rows, "dead-notice", "parent", name, |_| true)
        };
        assert!(recorded("watchdog", None));
        assert!(recorded("child", None));
        let own = step_record("child", "state", "", "working");
        assert!(!recorded("child", Some(own)));
        let mut start = step_record("ae", "conversation-new", "", "");
        start.target = Some("child".to_owned());
        assert!(!recorded("child", Some(start)));
    }

    #[test]
    fn a_held_challenge_reserves_its_own_turn_only() {
        let held = |summary| step_record("watchdog", "delivery-held", "L1", summary);
        let done = held("[paste-held] done-challenge confirmation 1/2");
        assert_eq!(done_step(&done, false, Some("L1")), Step::Delivered);
        assert_eq!(done_step(&done, false, Some("L2")), Step::Reset);
        let wait = held("[paste-held] wait-challenge blocked confirmation 1/2");
        assert_eq!(
            wait_step(&wait, false, Some("L1"), Blocked, &[]),
            Step::Delivered
        );
        assert_eq!(
            wait_step(&wait, false, Some("L1"), WaitingAgent, &[]),
            Step::Skip
        );
    }

    #[test]
    fn the_done_step_table_reads_each_record_by_its_first_matching_row() {
        let rows = [
            (
                "watchdog",
                "done-challenge",
                "L1",
                "",
                false,
                Step::Delivered,
            ),
            (
                "watchdog",
                "done-challenge",
                "L1",
                "[unconfirmed] confirmation 1/2",
                false,
                Step::Attempt,
            ),
            ("watchdog", "done-challenge", "L2", "", false, Step::Reset),
            ("watchdog", "done-challenge", "", "", false, Step::Reset),
            // Done matches an abandonment by its launch alone.
            (
                "watchdog",
                "delivery-abandoned",
                "L1",
                "refused: busy; blocked confirmation 1/2",
                false,
                Step::Attempt,
            ),
            ("watchdog", "delivery-abandoned", "", "", false, Step::Skip),
            ("watchdog", "nudge", "", "", false, Step::Skip),
            ("watchdog", "alert", "", "", false, Step::Skip),
            ("seat", "state", "done", "shipped", true, Step::Proof),
            ("seat", "done", "", "shipped", true, Step::Proof),
            ("seat", "state", "working", "", true, Step::Reset),
            (
                "watchdog",
                "wait-challenge",
                "L1",
                "blocked confirmation 1/2",
                false,
                Step::Reset,
            ),
            // #225 / F576 (lead ruling D4): a send to the seat is information.
            ("peer", "send", "", "", false, Step::Info),
            ("peer", "ask", "r1", "", false, Step::Reset),
            ("seat", "memo", "", "", true, Step::Info),
            (
                "watchdog",
                "done-held",
                "L1",
                "confirmation 2/2",
                false,
                Step::Held,
            ),
            (
                "watchdog",
                "done-held",
                "L2",
                "confirmation 2/2",
                false,
                Step::Skip,
            ),
            ("peer", "state", "done", "", false, Step::Reset),
        ];
        for (actor, action, reference, summary, own, want) in rows {
            let record = step_record(actor, action, reference, summary);
            assert_eq!(
                done_step(&record, own, Some("L1")),
                want,
                "{actor} {action} ref={reference} summary={summary}"
            );
        }
        let refless = step_record("watchdog", "delivery-abandoned", "", "");
        assert_eq!(done_step(&refless, false, None), Step::Attempt);
    }

    #[test]
    fn the_wait_step_table_judges_the_state_name_before_the_launch() {
        let rows = [
            (
                "watchdog",
                "wait-challenge",
                "L1",
                "blocked confirmation 1/2",
                false,
                Step::Delivered,
            ),
            (
                "watchdog",
                "wait-challenge",
                "L1",
                "[unconfirmed] blocked confirmation 1/2",
                false,
                Step::Attempt,
            ),
            (
                "watchdog",
                "wait-challenge",
                "L2",
                "blocked confirmation 1/2",
                false,
                Step::Reset,
            ),
            (
                "watchdog",
                "wait-challenge",
                "L2",
                "waiting-agent confirmation 1/2",
                false,
                Step::Skip,
            ),
            (
                "watchdog",
                "wait-challenge",
                "L1",
                "garbage",
                false,
                Step::Skip,
            ),
            (
                "watchdog",
                "delivery-abandoned",
                "L1",
                "refused: busy; blocked confirmation 1/2",
                false,
                Step::Attempt,
            ),
            (
                "watchdog",
                "delivery-abandoned",
                "L1",
                "refused: busy; waiting-agent confirmation 1/2",
                false,
                Step::Skip,
            ),
            (
                "watchdog",
                "delivery-abandoned",
                "L2",
                "refused: busy; blocked confirmation 1/2",
                false,
                Step::Skip,
            ),
            ("watchdog", "nudge", "", "", false, Step::Skip),
            ("watchdog", "alert", "", "", false, Step::Skip),
            ("watchdog", "done-challenge", "L1", "", false, Step::Reset),
            ("seat", "state", "blocked", "dep", true, Step::Proof),
            ("seat", "state", "waiting-agent", "", true, Step::Reset),
            // #225: information keeps the earned spacing; other news does not.
            ("seat", "send", "", "", true, Step::Info),
            ("peer", "send", "", "", false, Step::Info),
            ("peer", "ask", "r1", "", false, Step::News),
            ("telegram:1", "send", "", "", false, Step::Reset),
            ("peer", "paste-receipt", "", "", false, Step::Skip),
            ("peer", "resubmit", "", "", false, Step::Skip),
            ("seat", "resubmit", "", "", true, Step::Skip),
        ];
        for (actor, action, reference, summary, own, want) in rows {
            let record = step_record(actor, action, reference, summary);
            assert_eq!(
                wait_step(&record, own, Some("L1"), Blocked, &[]),
                want,
                "{actor} {action} ref={reference} summary={summary}"
            );
        }
        // `waiting-agent` alone ends on a reply to one of the seat's own asks.
        let answer = step_record("peer", "reply", "ae-1", "");
        let other = step_record("peer", "reply", "ae-9", "");
        assert_eq!(
            wait_step(&answer, false, None, WaitingAgent, &["ae-1"]),
            Step::Reset
        );
        assert_eq!(
            wait_step(&other, false, None, WaitingAgent, &["ae-1"]),
            Step::News
        );
        assert_eq!(
            wait_step(&answer, false, None, Blocked, &["ae-1"]),
            Step::News
        );
    }

    #[test]
    fn a_done_proof_opens_or_answers_and_a_wait_proof_also_refreshes_and_rearms() {
        let mut done = None;
        Episode::prove(&mut done, at_secs(0));
        Episode::prove(&mut done, at_secs(30));
        assert_eq!(
            done,
            Some(Episode::open(at_secs(0))),
            "proactive done: no change"
        );
        if let Some(episode) = done.as_mut() {
            episode.deliver(at_secs(60));
        }
        Episode::prove(&mut done, at_secs(90));
        assert_eq!(
            done.map(|e| (e.confirmations, e.anchor)),
            Some((1, at_secs(90)))
        );

        let mut wait = None;
        WaitEpisode::prove(&mut wait, at_secs(0), 2, None);
        assert_eq!(wait, Some(WaitEpisode::open(at_secs(0), 0, None)));
        WaitEpisode::prove(&mut wait, at_secs(30), 2, None);
        assert_eq!(
            wait,
            Some(WaitEpisode::open(at_secs(30), 0, None)),
            "proactive: re-anchor"
        );
        let challenge = |wait: &mut Option<WaitEpisode>, secs| {
            if let Some(current) = wait.as_mut() {
                current.episode.attempt();
                current.episode.deliver(at_secs(secs));
            }
        };
        challenge(&mut wait, 60);
        WaitEpisode::prove(&mut wait, at_secs(90), 2, None);
        assert_eq!(
            wait.as_ref().map(|w| (
                w.episode.confirmations,
                w.episode.anchor,
                w.episode.attempts,
                w.rung
            )),
            Some((1, at_secs(90), 1, 1)),
            "an answer is credited, keeps its attempts and climbs one rung"
        );
        challenge(&mut wait, 120);
        WaitEpisode::prove(&mut wait, at_secs(150), 2, None);
        assert_eq!(
            wait,
            Some(WaitEpisode::open(at_secs(150), 2, None)),
            "the Nth proof re-arms a fresh episode on the next rung"
        );
    }

    fn progress(lines: &[&str], now: &str, required: u8, cadence: u64) -> DoneProgress {
        done_progress(
            &log(lines),
            "aerewrite",
            "main",
            "opus5:builder",
            Some("launch-1"),
            Timestamp::parse(now).expect("test time"),
            cadence,
            required,
        )
    }

    const DONE_0: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"done","summary":"complete","actor_slot":"main","actor_session":"aerewrite"}"#;
    const CHALLENGE_1: &str = r#"{"ts":"2026-08-29T04:01:00Z","actor":"watchdog","action":"done-challenge","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite"}"#;
    const DONE_1: &str = r#"{"ts":"2026-08-29T04:01:30Z","actor":"opus5:builder","action":"state","ref":"done","summary":"proof one","actor_slot":"main","actor_session":"aerewrite"}"#;
    const CHALLENGE_2: &str = r#"{"ts":"2026-08-29T04:02:30Z","actor":"watchdog","action":"done-challenge","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite"}"#;
    const DONE_2: &str = r#"{"ts":"2026-08-29T04:03:00Z","actor":"opus5:builder","action":"state","ref":"done","summary":"proof two","actor_slot":"main","actor_session":"aerewrite"}"#;

    #[test]
    fn done_is_challenged_twice_then_confirmed_across_restart() {
        assert_eq!(
            progress(&[DONE_0], "2026-08-29T04:05:59Z", 2, 60),
            DoneProgress::Provisional {
                confirmations: 0,
                required: 2,
            }
        );
        assert_eq!(
            progress(&[DONE_0], "2026-08-29T04:06:00Z", 2, 60),
            DoneProgress::ChallengeDue {
                confirmations: 0,
                required: 2,
                done_age_secs: 360,
                attempts: 0,
            }
        );
        assert_eq!(
            progress(&[DONE_0, CHALLENGE_1], "2026-08-29T04:01:59Z", 2, 60),
            DoneProgress::Challenged {
                confirmations: 0,
                required: 2,
            },
            "journal reconstruction survives a daemon restart"
        );
        assert_eq!(
            progress(
                &[DONE_0, CHALLENGE_1, DONE_1],
                "2026-08-29T04:02:30Z",
                2,
                60
            ),
            DoneProgress::ChallengeDue {
                confirmations: 1,
                required: 2,
                done_age_secs: 60,
                attempts: 0,
            }
        );
        assert_eq!(
            progress(
                &[DONE_0, CHALLENGE_1, DONE_1, CHALLENGE_2, DONE_2],
                "2026-08-29T14:03:00Z",
                2,
                60,
            ),
            DoneProgress::Confirmed
        );
    }

    fn wprog(lines: &[&str], now: &str, state: WaitState) -> WaitProgress {
        wprog_as(lines, now, 2, 60, state, Some("launch-1"))
    }

    fn wprog_as(
        lines: &[&str],
        now: &str,
        required: u8,
        cadence: u64,
        state: WaitState,
        launch: Option<&str>,
    ) -> WaitProgress {
        wait_progress(
            &log(lines),
            "aerewrite",
            "main",
            "opus5:builder",
            launch,
            Timestamp::parse(now).expect("test time"),
            cadence,
            required,
            state,
        )
    }

    /// One-line `WaitProgress` constructors: every case runs at required 2
    /// except the zero-knob test, which asserts `None`.
    fn prov(c: u8) -> WaitProgress {
        WaitProgress::Provisional {
            confirmations: c,
            required: 2,
        }
    }
    fn due(c: u8, age: u64, attempts: u32) -> WaitProgress {
        WaitProgress::ChallengeDue {
            confirmations: c,
            required: 2,
            wait_age_secs: age,
            attempts,
        }
    }
    fn chall(c: u8) -> WaitProgress {
        WaitProgress::Challenged {
            confirmations: c,
            required: 2,
        }
    }
    fn lapsed(c: u8) -> WaitProgress {
        WaitProgress::Lapsed {
            confirmations: c,
            required: 2,
        }
    }

    const BLOCKED_0: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"dep down","actor_slot":"main","actor_session":"aerewrite"}"#;
    const WCHALLENGE_1: &str = r#"{"ts":"2026-08-29T04:01:00Z","actor":"watchdog","action":"wait-challenge","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite","summary":"blocked confirmation 1/2"}"#;
    const BLOCKED_1: &str = r#"{"ts":"2026-08-29T04:01:30Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"dep still down","actor_slot":"main","actor_session":"aerewrite"}"#;
    const WCHALLENGE_2: &str = r#"{"ts":"2026-08-29T04:02:30Z","actor":"watchdog","action":"wait-challenge","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite","summary":"blocked confirmation 2/2"}"#;
    const BLOCKED_2: &str = r#"{"ts":"2026-08-29T04:03:00Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"dep down, probe 2","actor_slot":"main","actor_session":"aerewrite"}"#;
    const WAGENT_0: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-agent","summary":"on colead","actor_slot":"main","actor_session":"aerewrite"}"#;
    const DECL_USER: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-user"}"#;
    const DECL_WAGENT: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-agent"}"#;
    const DECL_BLOCKED: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"dep"}"#;
    const DECL_DONE: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"done","summary":"shipped"}"#;
    const DECL_WORKING: &str = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"working","summary":"on it"}"#;
    const T00_30: &str = "2026-08-29T04:00:30Z";
    const T00_59: &str = "2026-08-29T04:00:59Z";
    const T01_00: &str = "2026-08-29T04:01:00Z";
    const T01_59: &str = "2026-08-29T04:01:59Z";
    const T02_00: &str = "2026-08-29T04:02:00Z";
    const T02_30: &str = "2026-08-29T04:02:30Z";
    const T03_30: &str = "2026-08-29T04:03:30Z";
    const T05_00: &str = "2026-08-29T04:05:00Z";
    const NEXT_DAY: &str = "2026-08-30T04:00:00Z";

    #[test]
    fn wait_is_challenged_twice_then_rearmed_never_confirmed() {
        let b = Blocked;
        assert_eq!(wprog(&[BLOCKED_0], T00_59, b), prov(0));
        assert_eq!(wprog(&[BLOCKED_0], T01_00, b), due(0, 60, 0));
        assert_eq!(wprog(&[BLOCKED_0, BLOCKED_1], T02_00, b), prov(0));
        assert_eq!(wprog(&[BLOCKED_0, BLOCKED_1], T02_30, b), due(0, 60, 0));
        assert_eq!(wprog(&[BLOCKED_0, WCHALLENGE_1], T01_59, b), chall(0));
        let one = &[BLOCKED_0, WCHALLENGE_1, BLOCKED_1];
        assert_eq!(wprog(one, T03_30, b), due(1, 120, 0));
        // The Nth proof re-arms a fresh episode — waits are never terminally
        // proven — and the re-ask recurs four cadences after that second
        // credited proof in a row: rung 2 (#225, I14).
        let full = &[BLOCKED_0, WCHALLENGE_1, BLOCKED_1, WCHALLENGE_2, BLOCKED_2];
        assert_eq!(wprog(full, T03_30, b), prov(0));
        assert_eq!(wprog(full, T05_00, b), prov(0));
        assert_eq!(wprog(full, "2026-08-29T04:07:00Z", b), due(0, 240, 0));
    }

    #[test]
    fn an_unanswered_wait_challenge_lapses_and_late_proof_keeps_credit() {
        let b = Blocked;
        assert_eq!(wprog(&[BLOCKED_0, WCHALLENGE_1], T02_00, b), lapsed(0));
        let late = BLOCKED_1.replace("04:01:30", "04:03:00");
        assert_eq!(wprog(&[BLOCKED_0, WCHALLENGE_1, &late], T03_30, b), prov(1));
    }

    #[test]
    fn wait_confirmation_is_strict_same_state() {
        let wagent = WAGENT_0.replace("04:00:00", "04:01:30");
        let stale = WCHALLENGE_1.replace("04:01:00", "04:02:00");
        let legs = &[BLOCKED_0, WCHALLENGE_1, &wagent, &stale];
        // The other wait state's declaration supersedes the blocked episode;
        // a stale challenge for the old state leaves the new one alone.
        assert_eq!(wprog(legs, T02_30, Blocked), WaitProgress::None);
        assert_eq!(wprog(&legs[1..4], T02_00, WaitingAgent), prov(0));
    }

    #[test]
    fn wait_counts_every_appended_line_without_dedup() {
        // Identical declarations around a same-second challenge: append order
        // rules, where done's legacy dedup would skip the second line.
        let b = Blocked;
        let challenge = WCHALLENGE_1.replace("04:01:00", "04:00:00");
        assert_eq!(
            wprog(&[BLOCKED_0, &challenge, BLOCKED_0], T00_30, b),
            prov(1)
        );
    }

    #[test]
    fn wait_survives_nudge_and_abandoned_footprints() {
        let b = Blocked;
        let nudge = r#"{"ts":"2026-08-29T04:01:15Z","actor":"watchdog","action":"nudge","target":"opus5:builder","target_slot":"main","target_session":"aerewrite"}"#;
        let legs = &[BLOCKED_0, WCHALLENGE_1, nudge, BLOCKED_1];
        assert_eq!(wprog(legs, T03_30, b), due(1, 120, 0));
        let unconfirmed = WCHALLENGE_1.replacen("blocked", "[unconfirmed] blocked", 1);
        assert_eq!(wprog(&[BLOCKED_0, &unconfirmed], T02_00, b), due(0, 120, 1));
        let abandoned = r#"{"ts":"2026-08-29T04:01:15Z","actor":"watchdog","action":"delivery-abandoned","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite","summary":"refused: busy pane; blocked confirmation 1/2"}"#;
        assert_eq!(
            wprog(&[BLOCKED_0, abandoned, WCHALLENGE_1], T01_59, b),
            chall(0)
        );
        let f = abandoned.replace("launch-1", "launch-9");
        assert_eq!(wprog(&[BLOCKED_0, &f], T02_00, b), due(0, 120, 0));
    }

    #[test]
    fn own_news_supersedes_a_wait_episode() {
        let b = Blocked;
        for state in ["working", "waiting-user", "done"] {
            let news = BLOCKED_1
                .replace("04:01:30", "04:02:00")
                .replace("blocked", state);
            let legs = &[BLOCKED_0, WCHALLENGE_1, &news];
            assert_eq!(
                wprog(legs, T02_30, b),
                WaitProgress::None,
                "{state} supersedes"
            );
        }
        // Inbound, only a human through a chat bridge ends a `blocked` wait: a
        // peer's message leaves the episode, and its challenge, standing.
        let human = r#"{"ts":"2026-08-29T04:02:00Z","actor":"telegram:42","action":"send","target":"opus5:builder","target_slot":"main","target_session":"aerewrite"}"#;
        let late = BLOCKED_1.replace("04:01:30", "04:03:00");
        let legs = &[BLOCKED_0, WCHALLENGE_1, human, &late];
        assert_eq!(wprog(legs, T03_30, b), prov(0));
        let peer = human.replace("telegram:42", "lead");
        let legs = &[BLOCKED_0, WCHALLENGE_1, &peer, &late];
        assert_eq!(wprog(legs, T03_30, b), prov(1));
    }

    #[test]
    fn crossed_challenges_reset_the_other_episode() {
        let done_challenge = WCHALLENGE_1.replace("wait-challenge", "done-challenge");
        assert_eq!(
            wprog(&[BLOCKED_0, &done_challenge], T02_00, Blocked),
            WaitProgress::None
        );
        // A wait challenge resets a done episode: the safe direction, with no
        // done-fold change.
        assert_eq!(
            progress(&[DONE_0, WCHALLENGE_1], T02_00, 2, 60),
            DoneProgress::None
        );
    }

    #[test]
    fn zero_knobs_leave_waits_unchallenged() {
        let l = Some("launch-1");
        assert_eq!(
            wprog_as(&[BLOCKED_0], NEXT_DAY, 0, 60, Blocked, l),
            WaitProgress::None
        );
        assert_eq!(
            wprog_as(&[WAGENT_0], NEXT_DAY, 2, 0, WaitingAgent, l),
            WaitProgress::None
        );
    }

    #[test]
    fn a_wait_challenge_walked_past_keeps_matching_wait_currency_only() {
        let cases = [
            (DECL_USER, None),
            (DECL_WAGENT, Some(QuietKind::WaitingAgent)),
            (DECL_BLOCKED, Some(QuietKind::Blocked)),
            (DECL_DONE, None),
        ];
        for (declaration, want) in cases {
            let events = log(&[declaration, WCHALLENGE_1]);
            let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
                .expect("the declaration stays selected under the challenge");
            assert_eq!(quiet_reason(&found), want);
        }
        // `working` declares no quiet state, so the pin is on currency itself.
        let events = log(&[DECL_WORKING, WCHALLENGE_1]);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("the working declaration stays selected");
        assert!(!declaration_current(&found));
    }

    #[test]
    fn wait_launch_matching_mirrors_done() {
        let b = Blocked;
        let wrong = WCHALLENGE_1.replace("launch-1", "launch-2");
        assert_eq!(wprog(&[BLOCKED_0, &wrong], T02_00, b), WaitProgress::None);
        let refless = WCHALLENGE_1.replace(r#","ref":"launch-1""#, "");
        assert_eq!(
            wprog_as(&[BLOCKED_0, &refless], T01_59, 2, 60, b, None),
            chall(0)
        );
    }

    #[test]
    fn zero_knobs_preserve_todays_done_without_challenges() {
        assert_eq!(
            progress(&[DONE_0], "2026-08-30T04:00:00Z", 0, 60),
            DoneProgress::Confirmed
        );
        assert_eq!(
            progress(&[DONE_0], "2026-08-30T04:00:00Z", 2, 0),
            DoneProgress::Confirmed
        );
    }

    #[test]
    fn done_cannot_preconfirm_and_same_second_order_is_append_order() {
        let repeated = DONE_1.replace("04:01:30", "04:00:00");
        assert_eq!(
            progress(&[DONE_0, &repeated], "2026-08-29T04:00:30Z", 2, 60),
            DoneProgress::Provisional {
                confirmations: 0,
                required: 2,
            }
        );
        let challenge = CHALLENGE_1.replace("04:01:00", "04:00:00");
        assert_eq!(
            progress(
                &[DONE_0, &challenge, &repeated],
                "2026-08-29T04:00:30Z",
                2,
                60,
            ),
            DoneProgress::Provisional {
                confirmations: 1,
                required: 2,
            }
        );
        assert_eq!(
            progress(
                &[DONE_0, &repeated, &challenge],
                "2026-08-29T04:00:30Z",
                2,
                60,
            ),
            DoneProgress::Challenged {
                confirmations: 0,
                required: 2,
            }
        );
    }

    #[test]
    fn an_unanswered_challenge_lapses_to_the_idle_path() {
        assert_eq!(
            progress(&[DONE_0, CHALLENGE_1], "2026-08-29T04:02:00Z", 2, 60),
            DoneProgress::Lapsed {
                confirmations: 0,
                required: 2,
            }
        );
    }

    #[test]
    fn a_late_answer_keeps_credit_until_an_inbound_boundary() {
        let late = DONE_1.replace("04:01:30", "04:03:00");
        assert_eq!(
            progress(&[DONE_0, CHALLENGE_1, &late], "2026-08-29T04:03:30Z", 2, 60,),
            DoneProgress::Provisional {
                confirmations: 1,
                required: 2,
            }
        );
        // An ACTIONABLE inbound record: since #225 a plain `send` is information.
        let inbound = r#"{"ts":"2026-08-29T04:02:00Z","actor":"lead","action":"ask","ref":"ae-1","target":"opus5:builder","target_slot":"main","target_session":"aerewrite"}"#;
        assert_eq!(
            progress(
                &[DONE_0, CHALLENGE_1, inbound, &late],
                "2026-08-29T04:03:30Z",
                2,
                60,
            ),
            DoneProgress::Provisional {
                confirmations: 0,
                required: 2,
            }
        );
    }

    #[test]
    fn an_own_non_done_declaration_ends_the_episode_without_credit() {
        let working = r#"{"ts":"2026-08-29T04:01:30Z","actor":"opus5:builder","action":"state","ref":"working","summary":"finishing tests","actor_slot":"main","actor_session":"aerewrite"}"#;
        assert_eq!(
            progress(
                &[DONE_0, CHALLENGE_1, working],
                "2026-08-29T04:02:00Z",
                2,
                60,
            ),
            DoneProgress::None,
            "only a later done can consume an outstanding challenge"
        );
    }

    #[test]
    fn a_successor_or_missing_launch_witness_inherits_no_confirmation() {
        let events = log(&[DONE_0, CHALLENGE_1, DONE_1]);
        assert_eq!(
            done_progress(
                &events,
                "aerewrite",
                "main",
                "opus5:builder",
                Some("launch-2"),
                Timestamp::parse("2026-08-29T04:02:00Z").expect("test time"),
                60,
                2,
            ),
            DoneProgress::Provisional {
                confirmations: 0,
                required: 2,
            }
        );
        assert_eq!(
            done_progress(
                &events,
                "aerewrite",
                "main",
                "opus5:builder",
                None,
                Timestamp::parse("2026-08-29T04:02:00Z").expect("test time"),
                60,
                2,
            ),
            DoneProgress::Provisional {
                confirmations: 0,
                required: 2
            },
            "no incarnation witness must not inherit journal credit"
        );
    }

    #[test]
    fn unconfirmed_delivery_does_not_arm_a_confirmation() {
        let unconfirmed =
            CHALLENGE_1.replacen('}', r#","summary":"[unconfirmed] done challenge"}"#, 1);
        assert!(crate::tracked::summary_is_unconfirmed(
            event(&unconfirmed).summary.as_deref()
        ));
        assert!(matches!(
            progress(&[DONE_0, &unconfirmed], "2026-08-29T04:01:30Z", 2, 60),
            DoneProgress::ChallengeDue { attempts: 1, .. }
        ));
    }

    #[test]
    fn failed_challenge_attempts_survive_restart_and_ignore_abandoned_nudges() {
        let first = CHALLENGE_1.replacen('}', r#","summary":"[unconfirmed] first"}"#, 1);
        let second = CHALLENGE_2.replacen('}', r#","summary":"[unconfirmed] second"}"#, 1);
        assert!(matches!(
            progress(&[DONE_0, &first, &second], "2026-08-29T04:03:30Z", 5, 60),
            DoneProgress::ChallengeDue { attempts: 2, .. }
        ));

        let abandoned_nudge = r#"{"ts":"2026-08-29T04:01:00Z","actor":"watchdog","action":"delivery-abandoned","target":"opus5:builder","target_slot":"main","target_session":"aerewrite"}"#;
        assert!(matches!(
            progress(&[DONE_0, abandoned_nudge], "2026-08-29T04:06:00Z", 5, 60),
            DoneProgress::ChallengeDue { attempts: 0, .. }
        ));
    }

    #[test]
    fn a_ref_less_watchdog_nudge_preserves_the_degraded_episode() {
        let challenge = CHALLENGE_1.replace(r#","ref":"launch-1""#, "");
        let nudge = r#"{"ts":"2026-08-29T04:02:00Z","actor":"watchdog","action":"nudge","target":"opus5:builder","target_slot":"main","target_session":"aerewrite"}"#;
        assert_eq!(
            done_progress(
                &log(&[DONE_0, &challenge, DONE_1, nudge]),
                "aerewrite",
                "main",
                "opus5:builder",
                None,
                Timestamp::parse("2026-08-29T04:02:30Z").expect("test time"),
                60,
                5,
            ),
            DoneProgress::ChallengeDue {
                confirmations: 1,
                required: 5,
                done_age_secs: 60,
                attempts: 0,
            },
            "a delivered nudge preserves both credit and the failed-attempt budget"
        );
    }

    #[test]
    fn delivered_challenges_never_spend_the_failure_budget() {
        let mut owned = vec![DONE_0.to_owned()];
        for round in 1..=3 {
            owned.push(format!(
                r#"{{"ts":"2026-08-29T04:{:02}:00Z","actor":"watchdog","action":"done-challenge","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite"}}"#,
                round * 2 - 1
            ));
            owned.push(format!(
                r#"{{"ts":"2026-08-29T04:{:02}:30Z","actor":"opus5:builder","action":"state","ref":"done","summary":"proof {round}","actor_slot":"main","actor_session":"aerewrite"}}"#,
                round * 2 - 1
            ));
        }
        let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
        assert_eq!(
            progress(&lines, "2026-08-29T04:06:30Z", 5, 60),
            DoneProgress::ChallengeDue {
                confirmations: 3,
                required: 5,
                done_age_secs: 60,
                attempts: 0,
            },
            "healthy delivered challenges never spend the failure budget"
        );
    }

    #[test]
    fn done_challenge_is_walked_past_without_ending_done() {
        let events = log(&[DONE_0, CHALLENGE_1]);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("done remains relevant");
        assert!(found.looked_past_done_challenge);
        assert_eq!(quiet_reason(&found), Some(QuietKind::Done));
    }

    #[test]
    fn abandoned_delivery_is_walked_past_without_ending_done() {
        let abandoned = r#"{"ts":"2026-08-29T04:01:00Z","actor":"watchdog","action":"delivery-abandoned","target":"opus5:builder","target_slot":"main","target_session":"aerewrite","summary":"refused: busy pane; confirmation 1/2"}"#;
        let events = log(&[DONE_0, abandoned]);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("done remains relevant");
        assert!(found.looked_past_abandoned);
        assert_eq!(quiet_reason(&found), Some(QuietKind::Done));
    }

    #[test]
    fn challenge_and_abandonment_do_not_extend_foreign_states() {
        for action in ["done-challenge", "delivery-abandoned"] {
            for state in ["waiting-user", "waiting-agent", "blocked"] {
                let declaration = format!(
                    r#"{{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"{state}"}}"#
                );
                let footprint = format!(
                    r#"{{"ts":"2026-08-29T04:01:00Z","actor":"watchdog","action":"{action}","target":"opus5:builder","ref":"launch-1","summary":"refused: busy pane; confirmation 1/2"}}"#
                );
                let events = log(&[&declaration, &footprint]);
                let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
                    .expect("declaration is walked back to");
                // An abandoned delivery is the episode's own footprint for a
                // matching wait, like a delivered challenge; foreign to rest.
                let want = match (action, state) {
                    ("delivery-abandoned", "waiting-agent") => Some(QuietKind::WaitingAgent),
                    ("delivery-abandoned", "blocked") => Some(QuietKind::Blocked),
                    _ => None,
                };
                assert_eq!(quiet_reason(&found), want, "{action} after {state}");
            }
        }
    }

    #[test]
    fn declaration_currency_has_one_owner_distinct_from_quietness() {
        let current = |declaration: &str, footprint: Option<&str>| {
            let mut lines = vec![declaration];
            lines.extend(footprint);
            let events = log(&lines);
            let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
                .expect("declaration selected");
            declaration_current(&found)
        };
        let working = r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"working"}"#;
        let nudge = r#"{"ts":"2026-08-29T04:01:00Z","actor":"watchdog","action":"nudge","target":"opus5:builder"}"#;
        assert!(current(working, None), "working is current but not quiet");
        assert!(
            !current(DONE_0, Some(nudge)),
            "ordinary nudge invalidates done"
        );
        assert!(
            current(DONE_0, Some(CHALLENGE_1)),
            "challenge preserves done currency"
        );
    }

    #[test]
    fn the_waiting_agent_ceiling_is_the_own_work_cap_times_the_nudge_cadence() {
        assert_eq!(OWN_WORK_AGE_CAP, 4, "the reused cap, unchanged");
        assert_eq!(waiting_agent_cap_secs(300), 1_200);
        assert_eq!(waiting_agent_cap_secs(60), 240);
        assert_eq!(
            waiting_agent_cap_secs(0),
            DEFAULT_IDLE_NUDGE_SECS * OWN_WORK_AGE_CAP,
            "0 switches nudging off and leaves the attention half on the default cadence"
        );
        assert!(
            !waiting_agent_escalated(1_199, 300),
            "one second short of the ceiling is still fresh"
        );
        assert!(
            waiting_agent_escalated(1_200, 300),
            "the boundary escalates"
        );
        assert!(
            waiting_agent_escalated(u64::MAX, 300),
            "saturates, never panics"
        );
        assert!(
            waiting_agent_escalated(1_200, 0),
            "a zero nudge knob must not delete the attention path"
        );
    }

    #[test]
    fn the_declaration_key_is_the_full_tuple_so_a_same_second_redeclare_re_arms() {
        let first = event(
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-user","summary":"review"}"#,
        );
        assert_eq!(
            declaration_key(&first),
            "state|2026-08-29T04:00:00Z|waiting-user|opus5:builder|review"
        );
        // Same second, same state, different reason — a genuinely new declaration.
        let second = event(
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-user","summary":"now something else"}"#,
        );
        assert_ne!(declaration_key(&first), declaration_key(&second));
        // An absent ref and summary render empty.
        let bare =
            event(r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"done"}"#);
        assert_eq!(
            declaration_key(&bare),
            "done|2026-08-29T04:00:00Z||opus5:builder|"
        );
    }

    #[test]
    fn throttle_matches_the_right_catalog_per_binary() {
        let claude = "⏺ API Error: Server is temporarily limiting requests";
        assert!(shows_throttle(claude, "claude"));
        assert!(shows_throttle("■ RateLimitError happened", "codex"));
        assert!(
            !shows_throttle("RESOURCE_EXHAUSTED now", "gemini"),
            "gemini draws no measured error row"
        );
        // A claude row must NOT trip a codex pane (per-tool rows).
        assert!(
            !shows_throttle(claude, "codex"),
            "claude's row is not codex's"
        );
    }

    #[test]
    fn an_empty_buffer_and_ordinary_prose_are_never_throttled() {
        assert!(!shows_throttle("", "claude"));
        assert!(
            !shows_throttle("working on the task, all normal here, no errors", "claude"),
            "ordinary prose is not throttling"
        );
        // A tool with no measured error row books no transient, whatever it shows.
        assert!(
            !shows_throttle("RateLimitError", "grok"),
            "grok draws no measured error row"
        );
    }

    #[test]
    fn throttle_classes_split_measured_limit_phrases_from_transient_ones() {
        // Every measured limit phrase books when the tool draws it on its OWN
        // notice row, and misses a binary that never measured it.
        for phrase in CLAUDE_LIMIT {
            let row = format!("  ⎿  {phrase} · resets 3pm");
            assert_eq!(
                throttle_class(&row, "claude"),
                Some(Throttle::LimitReached),
                "{phrase}"
            );
            assert_eq!(throttle_class(&row, "codex"), None, "{phrase}");
        }
        for phrase in CODEX_LIMIT {
            let row = format!("■ {phrase}.");
            assert_eq!(
                throttle_class(&row, "codex"),
                Some(Throttle::LimitReached),
                "{phrase}"
            );
            assert_eq!(throttle_class(&row, "claude"), None, "{phrase}");
        }
        for phrase in MUSE_LIMIT {
            let row = format!("◆ {phrase} · rest");
            assert_eq!(
                throttle_class(&row, "muse"),
                Some(Throttle::LimitReached),
                "{phrase}"
            );
            assert_eq!(throttle_class(&row, "claude"), None, "{phrase}");
        }
        // Every measured transient head books on its tool's OWN error row, and
        // misses the other tool.
        for head in CLAUDE_TRANSIENT {
            let row = format!("⏺ {head} · this may be a temporary capacity issue.");
            assert_eq!(
                throttle_class(&row, "claude"),
                Some(Throttle::Throttled),
                "{head}"
            );
            assert_eq!(throttle_class(&row, "codex"), None, "{head}");
        }
        for head in CODEX_TRANSIENT {
            let row = format!("■ {head}: try again later");
            assert_eq!(
                throttle_class(&row, "codex"),
                Some(Throttle::Throttled),
                "{head}"
            );
            assert_eq!(throttle_class(&row, "claude"), None, "{head}");
        }
        // A tool with no measured row books no transient, a bare phrase least of all.
        for (phrase, bin) in [
            ("Quota exceeded. Check your plan", "gemini"),
            ("RESOURCE_EXHAUSTED", "gemini"),
            ("HTTP 429 Too Many Requests", "grok"),
            ("503 Service Unavailable", "somethingelse"),
        ] {
            assert_eq!(throttle_class(phrase, bin), None, "{bin}: {phrase}");
        }
        for bin in ["claude", "codex", "gemini", "opencode", "grok"] {
            assert_eq!(throttle_class("", bin), None, "{bin}: empty buffer");
            assert_eq!(
                throttle_class("all normal, no errors", bin),
                None,
                "{bin}: prose"
            );
        }
    }

    /// opencode draws neither vendor's rows, and its own error box is drawn
    /// like its user box, so no borrowed row books either class on it.
    #[test]
    fn opencode_books_neither_class_from_borrowed_rows() {
        for row in [
            "  ⎿  You've hit your session limit · resets 3pm",
            "  ⎿  You're out of usage credits",
            "■ You’ve hit your usage limit.",
            "■ Quota exceeded. Check your plan and billing details.",
        ] {
            assert_eq!(throttle_class(row, "opencode"), None, "{row}");
        }
    }

    // Compose the measured title/counter shapes with the earlier measured
    // limit frame. The combined vendor limit view was not captured.
    #[test]
    fn unknownframe_the_late_limit_cell_stands_over_a_titled_box_and_counter() {
        use super::{LimitStanding, limit_standing};
        let mut rows: Vec<_> = LIMITED_CLAUDE.lines().map(str::to_owned).collect();
        let prompt = rows
            .iter()
            .rposition(|row| row.trim() == "❯")
            .expect("prompt");
        let width = rows[prompt + 1].chars().count();
        let suffix = " Probe title words (Branch 2) ─";
        let title = format!("{}{suffix}", "─".repeat(width - suffix.chars().count()));
        let counter = format!("{:>width$}", "9% until auto-compact", width = width - 2);
        assert_eq!(
            limit_standing(LIMITED_CLAUDE, "claude"),
            LimitStanding::Stands
        );
        rows[prompt - 1] = title.clone();
        let titled = rows.join("\n");
        assert_eq!(limit_standing(&titled, "claude"), LimitStanding::Stands);
        rows.insert(prompt - 1, counter.clone());
        let both = rows.join("\n");
        assert_eq!(limit_standing(&both, "claude"), LimitStanding::Stands);
        let invalid = both.replace(&title, &format!("─{title}"));
        assert_eq!(limit_standing(&invalid, "claude"), LimitStanding::NoBox);
        let wrong_counter = both.replace(
            &counter,
            &format!("{:>width$}", "9% until auto-compaction", width = width - 2),
        );
        assert_ne!(
            limit_standing(&wrong_counter, "claude"),
            LimitStanding::Stands
        );
        let work = both.replace(&counter, &format!("⏺ new work\n{counter}"));
        assert_ne!(limit_standing(&work, "claude"), LimitStanding::Stands);
    }

    const UNKNOWNFRAME_TITLE: &str = " Probe title words (Branch 2) ─";

    /// `frame` with a title composed into the upper rule of its empty box.
    fn unknownframe_titled(frame: &str) -> String {
        let mut rows: Vec<_> = frame.lines().map(str::to_owned).collect();
        let prompt = rows
            .iter()
            .rposition(|row| row.trim() == "❯")
            .expect("prompt");
        let width = rows[prompt + 1].trim_end().chars().count();
        rows[prompt - 1] = format!(
            "{}{UNKNOWNFRAME_TITLE}",
            "─".repeat(width - UNKNOWNFRAME_TITLE.chars().count())
        );
        rows.join("\n")
    }

    /// `frame` with the measured mode suffix of a running turn composed onto it.
    fn unknownframe_active(frame: &str) -> String {
        let mut rows: Vec<_> = frame.lines().map(str::to_owned).collect();
        let mode = rows
            .iter_mut()
            .rfind(|row| row.contains('⏵'))
            .expect("mode row");
        *mode = format!("{} · esc to interrupt", mode.trim_end());
        rows.join("\n")
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_the_titled_limit_cell() {
        use super::{LimitStanding, limit_standing};
        let idle = unknownframe_titled(LIMITED_CLAUDE);
        assert_eq!(limit_standing(&idle, "claude"), LimitStanding::Stands);
        let active = unknownframe_active(&idle);
        assert_ne!(limit_standing(&active, "claude"), LimitStanding::Stands);
    }

    /// The refusal names no cell where the frame shows none.
    #[test]
    fn unknownframe_a_running_titled_frame_without_a_limit_has_no_cell() {
        use super::{LimitStanding, limit_standing};
        let active = unknownframe_active(include_str!(
            "../../tests/fixtures/harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-80x23.txt"
        ));
        assert_eq!(limit_standing(&active, "claude"), LimitStanding::NoCell);
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_the_titled_limit_footer() {
        use super::limit_footer_idle;
        let frame = include_str!(
            "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
        );
        let rule = frame
            .lines()
            .map(str::trim_end)
            .rfind(|row| crate::harness_state::claude_border(row))
            .expect("lower rule");
        let width = rule.chars().count() - 2;
        let counted = format!("{}\n{:>width$}", frame.trim_end(), "9% until auto-compact");
        for idle in [unknownframe_titled(frame), counted] {
            assert!(limit_footer_idle(&idle, "claude"), "{idle}");
            let active = unknownframe_active(&idle);
            assert!(!limit_footer_idle(&active, "claude"), "{active}");
        }
    }

    /// The reconstructed login frame under a titled rule, styled, in the mode of
    /// a running turn.
    fn unknownframe_active_login() -> String {
        let styled = include_str!(
            "../../tests/fixtures/login-expiry/claude-login-expired-reconstructed.esc"
        );
        let title = format!(
            "{}{UNKNOWNFRAME_TITLE}",
            "─".repeat(45 - UNKNOWNFRAME_TITLE.chars().count())
        );
        let titled = styled.replacen(&"─".repeat(45), &title, 1);
        assert_ne!(titled, styled);
        assert!(super::login::confirmed(&titled, "claude"), "idle control");
        unknownframe_active(&titled)
    }

    /// The plain frame of [`unknownframe_active_login`] after a retry whose
    /// newest row is `newest`.
    fn unknownframe_active_retry(newest: &str) -> String {
        let plain = crate::sgr::plain_text(&unknownframe_active_login());
        let login = plain
            .lines()
            .find(|row| row.contains("Login reached its time limit"))
            .expect("login");
        plain.replace(login, &format!("{login}\n❯ retry\n{newest}"))
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_the_titled_login_candidate() {
        let plain = crate::sgr::plain_text(&unknownframe_active_login());
        assert!(!super::login::candidate(&plain, "claude"), "{plain}");
    }

    #[test]
    fn unknownframe_a_running_mode_row_refuses_the_confirmed_titled_login() {
        let styled = unknownframe_active_login();
        assert!(!super::login::confirmed(&styled, "claude"), "{styled}");
    }

    #[test]
    fn unknownframe_a_done_row_under_a_running_mode_row_recovers_no_login() {
        use super::login::{Newest, transcript};
        let frame = unknownframe_active_retry("✻ Brewed for 0s · done 4:48 PM");
        let observed = transcript(&frame, "claude").expect("titled frame");
        assert_ne!(observed.newest, Newest::Done, "{frame}");
        assert!(!observed.answered());
    }

    /// Recovery follows a running turn after its login row scrolled away, so the
    /// spinner and its echo stay readable in the running mode.
    #[test]
    fn unknownframe_a_running_titled_retry_keeps_its_spinner_and_echo() {
        use super::login::{Newest, transcript};
        let frame = unknownframe_active_retry("✢ Computing… (1s · ↓ 3 tokens)");
        let observed = transcript(&frame, "claude").expect("titled frame");
        assert_eq!(observed.newest, Newest::Spinner, "{frame}");
        assert_eq!(observed.echo.as_deref(), Some("❯ retry"));
    }

    #[test]
    fn unknownframe_login_recognition_and_recovery_share_the_titled_box() {
        use super::login::{Newest, candidate, confirmed, transcript};
        // The expired-login fixture is reconstructed. Compose its known error
        // row and style with the measured title/counter shape at its rule width.
        let styled = include_str!(
            "../../tests/fixtures/login-expiry/claude-login-expired-reconstructed.esc"
        );
        let rule = "─".repeat(45);
        let suffix = " Probe title words (Branch 2) ─";
        let title = format!("{}{suffix}", "─".repeat(45 - suffix.chars().count()));
        assert!(confirmed(styled, "claude"), "plain-rule control");
        let styled = styled.replacen(&rule, &title, 1);
        let counter = format!("{:>43}", "9% until auto-compact");
        for (above, below) in [("", ""), (counter.as_str(), ""), ("", counter.as_str())] {
            let frame = if above.is_empty() {
                styled.clone()
            } else {
                styled.replacen("\u{1b}[38;5;244m", &format!("{above}\n\u{1b}[38;5;244m"), 1)
            };
            let frame = if below.is_empty() {
                frame
            } else {
                format!("{}\n{below}\n", frame.trim_end())
            };
            let plain = crate::sgr::plain_text(&frame);
            assert!(candidate(&plain, "claude"), "{plain}");
            assert!(confirmed(&frame, "claude"), "{plain}");
            let with_draft = plain.replace("❯", "❯ draft");
            assert_ne!(plain, with_draft);
            assert!(!candidate(&with_draft, "claude"));

            let login = plain
                .lines()
                .find(|row| row.contains("Login reached its time limit"))
                .expect("login");
            let later = plain.replace(
                login,
                &format!("{login}\n❯ retry\n✻ Brewed for 0s · done 4:48 PM"),
            );
            assert!(!candidate(&later, "claude"));
            let observed = transcript(&later, "claude").expect("recovery frame");
            assert_eq!(observed.echo.as_deref(), Some("❯ retry"));
            assert_eq!(observed.newest, Newest::Done);
            assert!(observed.answered());
            let busy = later.replace(
                "✻ Brewed for 0s · done 4:48 PM",
                "✢ Computing… (1s · ↓ 3 tokens)",
            );
            let observed = transcript(&busy, "claude").expect("running frame");
            assert_eq!(observed.newest, Newest::Spinner);
            assert!(!observed.answered());
        }
    }

    const LIMITED_CLAUDE: &str =
        include_str!("../../tests/fixtures/harness-state/claude-limit-2.1.296-180x50.txt");

    /// The cell ends at its first blank or non-indented row, so a work row
    /// drawn right under it with no blank between is READ, not swallowed or
    /// skipped; an echo abutting the cell is read the same way.
    #[test]
    fn a_row_abutting_the_limit_cell_is_read_not_skipped() {
        use super::{LimitStanding, limit_standing};
        const ABUT: &str = "clau.de/reset\n\n✻ Baked for 0s · done 10:23 AM";
        assert_eq!(LIMITED_CLAUDE.matches(ABUT).count(), 1);
        for (below, standing) in [
            (
                "⏺ abutting work",
                LimitStanding::RowAfterCell("⏺ abutting work".to_owned()),
            ),
            ("❯ abutting echo", LimitStanding::Stands),
            (
                "❯ abutting echo\n⏺ then work",
                LimitStanding::RowAfterCell("⏺ then work".to_owned()),
            ),
        ] {
            let frame = LIMITED_CLAUDE.replacen(ABUT, &format!("clau.de/reset\n{below}"), 1);
            assert_eq!(limit_standing(&frame, "claude"), standing, "{below}");
        }
    }

    /// The box is the newest bare prompt row WITH a rule directly above it: a
    /// bare prompt row under anything else is no box.
    #[test]
    fn a_limit_stands_only_over_a_box_with_a_rule_above_its_prompt() {
        use super::{LimitStanding, limit_standing};
        assert_eq!(
            limit_standing(LIMITED_CLAUDE, "claude"),
            LimitStanding::Stands
        );
        let mut rows: Vec<&str> = LIMITED_CLAUDE.lines().collect();
        let prompt = rows
            .iter()
            .rposition(|row| row.trim() == "❯")
            .expect("the box prompt row");
        assert!(rows[prompt - 1].starts_with('─'), "a rule above the prompt");
        rows[prompt - 1] = "not a rule";
        assert_eq!(
            limit_standing(&rows.join("\n"), "claude"),
            LimitStanding::NoBox
        );
    }

    /// The notice counts only inside the bottom window, measured up from the
    /// last non-blank row: trailing blank rows move nothing.
    #[test]
    fn a_limit_notice_counts_only_inside_the_bottom_window() {
        let under = |row: &str, rows: usize| format!("{row}\n{}\n\n", "ink\n".repeat(rows));
        for (bin, row, window) in [
            ("codex", "■ You’ve hit your usage limit.", 16),
            ("claude", "  ⎿  You've hit your session limit", 20),
            ("muse", "◆ Usage limit reached · /upgrade", 16),
            (
                "opencode",
                "   ⬝⬝⬝⬝⬝⬝⬝⬝ Free usage exceeded, subscribe to Go [retrying in 16h 10m attempt #1]",
                8,
            ),
        ] {
            assert!(
                limit_notice(&under(row, window - 1), bin).is_some(),
                "{bin}: the window's top row"
            );
            assert!(
                limit_notice(&under(row, window), bin).is_none(),
                "{bin}: one row above the window"
            );
        }
    }

    /// The marker is column-exact, and the text after it STARTS with a phrase:
    /// a quote is indented, and a phrase mid-row is somebody's prose.
    #[test]
    fn a_limit_notice_is_column_exact_and_starts_with_its_phrase() {
        for (row, bin, books) in [
            ("  ⎿  You've hit your session limit", "claude", true),
            ("  ⎿ \u{a0}You've hit your session limit", "claude", true),
            ("   ⎿  You've hit your session limit", "claude", false),
            (" ⎿  You've hit your session limit", "claude", false),
            ("       ⎿  You've hit your session limit", "claude", false),
            ("  ⎿  60:    \"You've hit your\",", "claude", false),
            ("■ You’ve hit your usage limit.", "codex", true),
            (" ■ You’ve hit your usage limit.", "codex", false),
            ("  └ ■ You’ve hit your usage limit.", "codex", false),
            (
                "■ stream error: You’ve hit your usage limit",
                "codex",
                false,
            ),
            ("◆ Usage limit reached · /upgrade", "muse", true),
            (
                "◆ model failed: API error 429 [request_id=6e434b52]: x",
                "muse",
                true,
            ),
            (" ◆ Usage limit reached · /upgrade", "muse", false),
            ("  ◆ Usage limit reached · /upgrade", "muse", false),
            ("❯ ◆ Usage limit reached · /upgrade", "muse", false),
            ("◆ Working (12s · esc to interrupt)", "muse", false),
            (
                "◆ model failed: transport error [net-timeout]:",
                "muse",
                false,
            ),
        ] {
            assert_eq!(limit_notice(row, bin).is_some(), books, "{row:?}");
        }
        for bin in ["gemini", "grok", "muse", "agy", "somethingelse"] {
            assert_eq!(limit_notice("■ You’ve hit your usage limit.", bin), None);
        }
    }

    /// `OpenCode` 1.19.3's free-tier limit footer, as measured: three spaces, the
    /// spinner run, a space and the vendor's words with the retry time.
    const OPENCODE_TAIL: &str =
        "Free usage exceeded, subscribe to Go [retrying in 16h 10m attempt #1]";

    /// The measured `OpenCode` frames are the seat on its free-tier usage limit:
    /// whichever glyphs the spinner shows, the reader books the limit and quotes
    /// the vendor's cell, the retry time included. Expected strings are written
    /// out from the frames; the cutter projects `•` to `?`.
    #[test]
    fn an_opencode_free_usage_footer_reads_as_a_usage_limit() {
        for (fixture, notice) in [
            (
                "spinner-dots",
                "Free usage exceeded, subscribe to Go [retrying in 16h 10m attempt #1]        \
                 esc interrupt    ? OpenCode 1.19.3",
            ),
            (
                "spinner-mixed",
                "Free usage exceeded, subscribe to Go [retrying in 16h 9m attempt #1]   \
                 esc again to interrupt",
            ),
        ] {
            let frame = claude_frame(&format!("opencode-limit/{fixture}.txt"));
            assert_eq!(
                throttle_class(&frame, "opencode"),
                Some(Throttle::LimitReached),
                "{fixture}"
            );
            assert_eq!(
                limit_notice(&frame, "opencode").as_deref(),
                Some(notice),
                "{fixture}"
            );
            assert!(shows_throttle(&frame, "opencode"), "{fixture}");
        }
    }

    /// A transcript that QUOTES the words, in every shape the quote takes inside
    /// the bottom window, and the availability failure `opencode run` prints,
    /// are no usage limit: the first has no spinner footer, the second is not a
    /// limit at all and is no transient throttle either.
    #[test]
    fn an_opencode_quote_or_availability_error_is_no_usage_limit() {
        for fixture in ["transcript-quote", "endpoint-unavailable"] {
            let frame = claude_frame(&format!("opencode-limit/{fixture}.txt"));
            assert_eq!(throttle_class(&frame, "opencode"), None, "{fixture}");
            assert_eq!(limit_notice(&frame, "opencode"), None, "{fixture}");
        }
        let spinning =
            "   ⬝⬝⬝⬝⬝⬝⬝⬝ Endpoint is unavailable [retrying in 5s attempt #1]   esc interrupt";
        assert_eq!(throttle_class(spinning, "opencode"), None);
    }

    /// The `OpenCode` row is spinner-exact: three spaces, at least one spinner
    /// glyph, at least one space or NBSP, then the phrase at the start of the
    /// text. A quote is indented otherwise or carries other furniture; a
    /// phrase mid-row is somebody's prose.
    #[test]
    fn an_opencode_limit_row_is_spinner_exact() {
        let tail = OPENCODE_TAIL;
        for (row, books) in [
            (format!("   ⬝⬝⬝⬝⬝⬝⬝⬝ {tail}"), true),
            (format!("   ■■■■⬝⬝⬝⬝ {tail}"), true),
            (format!("   ⬝ {tail}"), true),
            (format!("   ■ {tail}"), true),
            (format!("   ⬝⬝⬝\u{a0}{tail}"), true),
            (format!("   ⬝⬝⬝ \u{a0} {tail}"), true),
            (format!("   ⬝⬝⬝⬝⬝⬝⬝⬝ {tail}   esc interrupt"), true),
            (format!("   ⬝{tail}"), false),
            (format!("   ⬝⬝⬝⬝⬝⬝⬝⬝{tail}"), false),
            (format!("⬝⬝⬝⬝⬝⬝⬝⬝ {tail}"), false),
            (format!(" ⬝⬝⬝ {tail}"), false),
            (format!("  ⬝⬝⬝ {tail}"), false),
            (format!("    ⬝⬝⬝ {tail}"), false),
            (format!("     ⬝⬝⬝⬝⬝⬝⬝⬝ {tail}"), false),
            (format!("   {tail}"), false),
            (format!("    {tail}"), false),
            (format!("   • {tail}"), false),
            (format!("   ⎿ {tail}"), false),
            (format!("   ▣ {tail}"), false),
            (format!("   ⬝⬝x⬝ {tail}"), false),
            (format!("   x⬝⬝ {tail}"), false),
            (format!("  ┃  {tail}"), false),
            (format!("   ⬝⬝⬝ the footer said: {tail}"), false),
            (
                "   ⬝⬝⬝ free usage exceeded, subscribe to Go".to_owned(),
                false,
            ),
            ("   ⬝⬝⬝ Endpoint is unavailable".to_owned(), false),
        ] {
            assert_eq!(limit_notice(&row, "opencode").is_some(), books, "{row:?}");
        }
        let row = format!("   ⬝⬝⬝⬝⬝⬝⬝⬝ {tail}");
        for bin in [
            "claude",
            "codex",
            "muse",
            "gemini",
            "grok",
            "agy",
            "somethingelse",
        ] {
            assert_eq!(limit_notice(&row, bin), None, "{bin}");
        }
    }

    /// The notice is the NEWEST cell in the window, joined across its wrapped
    /// rows up to the first blank row and projected through the one menu-text
    /// cutter — the reset time codex wraps onto the next row included.
    #[test]
    fn a_limit_notice_quotes_the_newest_vendor_cell() {
        let frame =
            format!("{CODEX_BANNER}\n\n› a synthetic message\n\n{CODEX_BANNER}{CODEX_BOTTOM}");
        assert_eq!(
            limit_notice(&frame, "codex").as_deref(),
            Some(
                "You?ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage \
                 to purchase more credits or try again at Sep 26th, 2026 10:11 AM."
            )
        );
        let older = format!(
            "  ⎿  You've hit your weekly limit\n\n  ⎿  You've hit your session limit\n     \
             /upgrade to increase your usage limit.\n\n{CLAUDE_CHROME}"
        );
        assert_eq!(
            limit_notice(&older, "claude").as_deref(),
            Some("You've hit your session limit /upgrade to increase your usage limit.")
        );
        let long = format!("■ You’ve hit your usage limit. {}", "x".repeat(300));
        let clipped = limit_notice(&long, "codex").unwrap_or_default();
        assert_eq!(clipped.chars().count(), 160);
        assert!(clipped.ends_with('…'));
        // Muse joins the 46-column wrapped banner across its continuation
        // rows; the newest row (the per-turn 429) wins over the older banner.
        // The cutter projects `·` to `?`, as it does codex's U+2019.
        let wrapped = "◆ Usage limit reached · /upgrade\n  (https://accountscenter.meta.com/muse_code/?\n  ep=xgrade) for increased limits, or wait for\n  usage to reset at 12:56 AM";
        assert_eq!(
            limit_notice(&format!("{wrapped}\n\n{MUSE_BOTTOM}"), "muse").as_deref(),
            Some(
                "Usage limit reached ? /upgrade (https://accountscenter.meta.com/muse_code/? \
                 ep=xgrade) for increased limits, or wait for usage to reset at 12:56 AM"
            )
        );
        let both = format!("{MUSE_BANNER}\n\n❯ a synthetic prompt\n\n{MUSE_429}\n\n{MUSE_BOTTOM}");
        assert_eq!(
            limit_notice(&both, "muse").as_deref(),
            Some(
                "model failed: API error 429 [request_id=6e434b52-aa01-4a0f-9107-e6e3b61cfaed]: \
                 Subscription quota exhausted. Your usage window resets at 2026-09-14T22:56:52Z. …"
            )
        );
    }

    /// What the measured menu quotes: its options in drawing order, selection
    /// glyph dropped, joined with one space — written out from the frame, not
    /// computed by the reader.
    const LIMIT_MENU_NOTICE: &str = "1. Stop and wait for limit to reset 2. Wait here, then \
        continue automatically at Oct 18 at 2am 3. Switch to usage credits";

    /// The measured claude limit menu is the seat on its usage limit: the
    /// reader books it as a limit notice and quotes the options, the reset
    /// time included, whichever option is selected, however the pane wraps it,
    /// and whichever of the account's other options it draws.
    #[test]
    fn a_claude_limit_menu_reads_as_a_usage_limit() {
        let frame = claude_frame("claude-limit-menu/claude-limit-menu-39col.txt");
        assert_eq!(
            limit_notice(&frame, "claude").as_deref(),
            Some(LIMIT_MENU_NOTICE)
        );
        assert_eq!(
            throttle_class(&frame, "claude"),
            Some(Throttle::LimitReached)
        );
        let rows = super::limit_rows(&frame, "claude").unwrap_or_default();
        assert_eq!(
            rows.iter().map(|row| row.trim()).collect::<Vec<_>>(),
            [
                "What do you want to do?",
                "❯ 1. Stop and wait for limit to reset",
                "2. Wait here, then continue",
                "automatically at Oct 18 at 2am",
                "3. Switch to usage credits",
            ]
        );
        assert!(super::limit_menu_idle(&frame, "claude"));

        // The human arrowed to option 2: the selection moves, the quote does not.
        let moved = frame
            .replace("  ❯ 1. Stop", "    1. Stop")
            .replace("    2. Wait here", "  ❯ 2. Wait here");
        assert_eq!(
            limit_notice(&moved, "claude").as_deref(),
            Some(LIMIT_MENU_NOTICE)
        );
        // A wide pane draws option 2 on one row under a wider rule.
        let rule = "─".repeat(80);
        let wide = format!(
            "❯ /rate-limit-options\n{rule}\n  What do you want to do?\n  ❯ 1. Stop and wait for \
             limit to reset\n    2. Wait here, then continue automatically at Oct 18 at 2am\n    \
             3. Switch to usage credits\n  Enter to confirm · Esc to cancel\n"
        );
        assert_eq!(
            limit_notice(&wide, "claude").as_deref(),
            Some(LIMIT_MENU_NOTICE)
        );
        // An account without credits draws fewer options: the stop option alone is required.
        let fewer: String = frame
            .lines()
            .filter(|row| !row.contains("Switch to usage credits"))
            .fold(String::new(), |mut text, row| {
                text.push_str(row);
                text.push('\n');
                text
            });
        assert_eq!(
            limit_notice(&fewer, "claude").as_deref(),
            Some(
                "1. Stop and wait for limit to reset 2. Wait here, then continue automatically \
                 at Oct 18 at 2am"
            )
        );
        // Trailing blank rows move nothing: the window is measured from the ink.
        assert!(limit_notice(&format!("{frame}\n\n\n"), "claude").is_some());
    }

    const DECEMBER_LIMIT_MENU: &str = include_str!(
        "../../tests/fixtures/claude-limit-menu/claude-limit-menu-2026-12-21-39col.txt"
    );

    #[test]
    fn the_december_limit_menu_proves_the_limit_over_an_empty_dialog() {
        const OPTIONS: &str = "1. Stop and wait for limit to reset 2. Wait here, then continue \
            automatically at Dec 23 at 12am 3. Switch to usage credits";
        let notice = limit_notice(DECEMBER_LIMIT_MENU, "claude").unwrap_or_default();
        assert!(
            notice.contains("resets Dec 23 at 12am (Europe/Vienna)"),
            "{notice}"
        );
        assert_eq!(
            throttle_class(DECEMBER_LIMIT_MENU, "claude"),
            Some(Throttle::LimitReached)
        );
        assert!(super::limit_menu_idle(DECEMBER_LIMIT_MENU, "claude"));
        assert_eq!(claude(DECEMBER_LIMIT_MENU), None);

        let october = claude_frame("claude-limit-menu/claude-limit-menu-39col.txt");
        assert!(super::limit_menu_idle(&october, "claude"));

        // The vendor notice is an independent reader. Remove it to prove the
        // new dialog itself still books the limit, including its wrapped stop.
        let dialog = DECEMBER_LIMIT_MENU
            .lines()
            .skip(3)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(limit_notice(&dialog, "claude").as_deref(), Some(OPTIONS));
        assert!(super::limit_menu_idle(&dialog, "claude"));
        let moved = dialog
            .replace("  ❯ 1. Stop", "    1. Stop")
            .replace("    3. Switch", "  ❯ 3. Switch");
        // Selection changes neither the limit nor its stop proof. A caller
        // that answers the dialog must independently prove its selection.
        assert_eq!(limit_notice(&moved, "claude").as_deref(), Some(OPTIONS));
        assert!(super::limit_menu_idle(&moved, "claude"));
        for bin in ["codex", "muse", "opencode", "agy"] {
            assert!(!super::limit_menu_idle(DECEMBER_LIMIT_MENU, bin), "{bin}");
        }
    }

    #[test]
    fn the_december_limit_dialog_still_requires_its_own_complete_frame() {
        let no_proof = |frame: &str, why: &str| {
            assert!(!super::limit_menu_idle(frame, "claude"), "{why}");
        };
        let spinner = claude_frame("harness-state/claude-busy-167x40.txt");
        let busy = spinner
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!busy.is_empty());
        no_proof(&format!("{busy}\n{DECEMBER_LIMIT_MENU}"), "running turn");
        no_proof(
            &DECEMBER_LIMIT_MENU.replace("What do you want to do?", "Which model should answer?"),
            "different title",
        );
        no_proof(
            &DECEMBER_LIMIT_MENU.replace("enter to confirm · esc to cancel", "esc to cancel"),
            "different hint",
        );
        no_proof(&DECEMBER_LIMIT_MENU.replace("❯", " "), "missing selection");
        no_proof(
            &DECEMBER_LIMIT_MENU.replace("       reset", "       later"),
            "different continuation",
        );
        no_proof(
            &DECEMBER_LIMIT_MENU.replace("       reset", "    2. reset"),
            "the next numbered option cannot complete option 1",
        );
        no_proof(
            &DECEMBER_LIMIT_MENU.replace(&"▔".repeat(39), &"▔".repeat(20)),
            "short rule",
        );
        no_proof(
            &DECEMBER_LIMIT_MENU.replacen('▔', "─", 1),
            "mixed rule glyphs",
        );
        no_proof(&DECEMBER_LIMIT_MENU.replace('▔', "-"), "ASCII rule");
        let quote = DECEMBER_LIMIT_MENU
            .lines()
            .map(|row| format!("⏺ {row}"))
            .collect::<Vec<_>>()
            .join("\n");
        let transcript = format!("{quote}\n{CLAUDE_CHROME}\n");
        no_proof(&transcript, "quoted dialog above a composer");
        assert_eq!(limit_notice(&transcript, "claude"), None);
        let dismissed = DECEMBER_LIMIT_MENU
            .lines()
            .take(3)
            .collect::<Vec<_>>()
            .join("\n");
        no_proof(&dismissed, "notice remains but the dialog is gone");
        no_proof(
            &format!("{DECEMBER_LIMIT_MENU}\n{CLAUDE_CHROME}"),
            "dialog in history",
        );
    }

    #[test]
    fn the_december_menu_requires_a_numbered_stop_with_its_own_continuation() {
        // Remove the independent limit notice above the rule.
        let dialog = DECEMBER_LIMIT_MENU
            .lines()
            .skip(3)
            .collect::<Vec<_>>()
            .join("\n");
        let other_selected = dialog
            .replace("  ❯ 1. Stop", "    1. Stop")
            .replace("    2. Wait", "  ❯ 2. Wait");
        let continuation_only = other_selected
            .replace(
                "    1. Stop and wait for limit to",
                "    1. Resume the session",
            )
            .replace(
                "       reset",
                "       Stop and wait for limit to\n       reset",
            );
        let same_indent = other_selected.replace("       reset", "    reset");
        let orphan_selection = dialog
            .replace("  ❯ 1. Stop", "    1. Stop")
            .replace("       automatically", "  ❯    automatically");
        for (frame, why) in [
            (
                continuation_only,
                "the text is a continuation of an unrelated option",
            ),
            (
                same_indent,
                "the second row is not indented deeper than the option",
            ),
            (
                orphan_selection,
                "the selection glyph is not on a numbered option",
            ),
        ] {
            assert_ne!(frame, dialog, "{why}: changed specimen");
            assert_eq!(limit_notice(&frame, "claude"), None, "{why}\n{frame}");
            assert!(!super::limit_menu_idle(&frame, "claude"), "{why}\n{frame}");
        }
    }

    #[test]
    fn the_december_menu_rule_does_not_change_other_prompt_readers() {
        let trust = claude_frame("claude-trust/claude-trust-modal-80x24.txt");
        assert!(claude(&trust).is_some());
        let other_rule = trust.replace('─', "▔");
        assert_eq!(claude(&other_rule), None);
        assert!(!super::limit_menu_idle(&other_rule, "claude"));
    }

    const DECEMBER_COPY_SESSION: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-copy-session-account-2026-12-21-80col.txt"
    );

    #[test]
    fn the_december_account_copy_prompt_requires_a_human_for_either_selection() {
        let copy_selected = DECEMBER_COPY_SESSION
            .replace("❯ Exit Claude Code", "  Exit Claude Code")
            .replace("  Copy to user@example.com", "❯ Copy to user@example.com");
        for frame in [DECEMBER_COPY_SESSION, &copy_selected] {
            let prompt = claude(frame).expect("the account-copy choice needs the human");
            assert_eq!(prompt.question, "This session belongs to another account");
            assert_eq!(prompt.keys, "enter to confirm · esc to exit");
            assert!(prompt.trust.is_none(), "not an automatic trust answer");
            assert!(!prompt.dismiss, "not an automatically dismissed panel");
            assert_eq!(limit_notice(frame, "claude"), None);
        }
        let history = format!("{DECEMBER_COPY_SESSION}\n{CLAUDE_CHROME}");
        assert!(claude(&history).is_none(), "the copy choice is in history");
        for bin in ["codex", "muse", "opencode", "agy"] {
            assert!(
                super::human_prompt_class(DECEMBER_COPY_SESSION, bin).is_none(),
                "{bin}"
            );
        }
    }

    const CONSENT2354_TEAM_WIDE: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-2.1.354-account-team-120x40.txt"
    );
    const CONSENT2354_TEAM_NARROW: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt"
    );
    const CONSENT2354_MAX: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-2.1.354-account-max-120x40.txt"
    );

    #[test]
    fn consent2354_the_measured_account_prompts_need_a_human_for_every_selection() {
        for (name, frame) in [
            ("Team wide", CONSENT2354_TEAM_WIDE),
            ("Team wrapped", CONSENT2354_TEAM_NARROW),
            ("Max", CONSENT2354_MAX),
            ("2.1.353", DECEMBER_COPY_SESSION),
        ] {
            for choice in ["Exit Claude Code", "Change login", "Copy to "] {
                let selected = frame
                    .replace("❯ Exit Claude Code", "  Exit Claude Code")
                    .replace(&format!("  {choice}"), &format!("❯ {choice}"));
                assert_eq!(selected.matches('❯').count(), frame.matches('❯').count());
                let prompt =
                    claude(&selected).unwrap_or_else(|| panic!("{name} / {choice}: {selected}"));
                assert_eq!(prompt.kind, super::DialogKind::AccountSession);
                assert_eq!(prompt.question, "This session belongs to another account");
                assert_eq!(prompt.keys, "enter to confirm · esc to exit");
                assert!(prompt.trust.is_none(), "never trust");
                assert!(!prompt.dismiss, "never dismiss");
                assert!(prompt.warnings.is_empty(), "no account identity in notices");
                assert_eq!(limit_notice(&selected, "claude"), None);
            }
        }
    }

    #[test]
    fn consent2354_requires_its_own_rule_option_rows_and_live_hint() {
        let frame = CONSENT2354_TEAM_NARROW;
        assert!(claude(frame).is_some());
        let mut quotation = String::new();
        for row in frame.lines() {
            quotation.push_str("> ");
            quotation.push_str(row);
            quotation.push('\n');
        }
        for (why, changed) in [
            (
                "title",
                frame.replace(
                    "This session belongs to another account",
                    "A quoted account dialog",
                ),
            ),
            ("mixed rule", frame.replacen('─', "▔", 1)),
            (
                "short rule",
                frame.replace(&"─".repeat(80), &"─".repeat(12)),
            ),
            (
                "missing live hint",
                frame.replace("enter to confirm · esc to exit", "enter to confirm"),
            ),
            ("history", format!("{frame}\n{CLAUDE_CHROME}")),
            ("quotation", quotation),
        ] {
            assert_ne!(changed, frame, "{why}: changed specimen");
            assert!(claude(&changed).is_none(), "{why}: {changed}");
        }
        for bin in ["codex", "agy", "muse", "opencode", "claude-other"] {
            assert!(super::human_prompt_class(frame, bin).is_none(), "{bin}");
        }
        let imports = include_str!(
            "../../tests/fixtures/claude-copy-session/claude-2.1.354-external-imports-120x40.txt"
        );
        assert!(
            claude(imports).is_none_or(|prompt| prompt.kind != super::DialogKind::AccountSession)
        );
    }

    #[test]
    fn consent2354_live_drift_and_unmeasured_org_are_named_holds() {
        // Negative answer-control derived from the owner-described shape, not
        // a measured organization frame. The old account title and hint are
        // still the only inputs needed to name a human decision.
        let org = CONSENT2354_TEAM_WIDE
            .replace("another account", "another organization")
            .replace("    Change login", "    Change login\n    Continue, and don't ask again for Example Data Processing Co");
        let drift = CONSENT2354_TEAM_NARROW.replace("    continue", "    review later");
        for frame in [&org, &drift] {
            let prompt = claude(frame).expect("conservative live human hold");
            assert_eq!(prompt.kind, super::DialogKind::AccountSession);
            assert!(prompt.trust.is_none());
            assert!(!prompt.dismiss);
            assert!(prompt.warnings.is_empty());
            assert!(claude(&format!("{frame}\n{CLAUDE_CHROME}")).is_none());
            assert!(super::human_prompt_class(frame, "codex").is_none());
        }
    }

    const ORG_TEAM: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-2.1.358-claude-to-mic-80col.txt"
    );
    const ORG_MAX: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-2.1.358-mic-to-claude-80col.txt"
    );
    const ORG_RESUME: &str =
        include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-resume-99col.txt");

    #[test]
    fn orgform_copy_stays_third_in_both_directions_and_on_resume() {
        for frame in [ORG_TEAM, ORG_MAX, ORG_RESUME] {
            let original =
                super::account_form(frame, "claude").expect("measured organization form");
            for (index, choice) in [
                "Exit Claude Code",
                "Change login",
                "Copy to ",
                "Continue, and don't ask again for ",
            ]
            .iter()
            .enumerate()
            {
                let shown = frame
                    .replace("❯ Exit Claude Code", "  Exit Claude Code")
                    .replace(&format!("  {choice}"), &format!("❯ {choice}"));
                let prompt = claude(&shown).expect("live human decision");
                assert_eq!(prompt.kind, super::DialogKind::AccountSession);
                assert!(prompt.trust.is_none() && !prompt.dismiss && prompt.warnings.is_empty());
                let form = super::account_form(&shown, "claude").expect("selection");
                assert_eq!((form.selected, form.copy), (index, 2));
                assert_eq!(form.body, original.body);
            }
            assert!(super::account_form(frame, "codex").is_none());
            assert!(super::account_form(&format!("{frame}\n{CLAUDE_CHROME}"), "claude").is_none());
        }
        let wider = ORG_TEAM.replacen(&"─".repeat(80), &"─".repeat(96), 1);
        assert!(super::account_form(&wider, "claude").is_some());
    }

    #[test]
    fn orgform_both_rows_before_the_hint_must_be_blank_before_any_key() {
        for (frame, second) in [
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-copy.txt"
                ),
                false,
            ),
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-copy.txt"
                ),
                false,
            ),
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt"
                ),
                true,
            ),
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"
                ),
                true,
            ),
        ] {
            let proven = |screen: &str| {
                if second {
                    super::copy_confirm(screen, "claude").is_some()
                } else {
                    super::account_form(screen, "claude").is_some()
                }
            };
            assert!(proven(frame), "untouched capture: {frame}");
            let (options, hint) = frame
                .rsplit_once("\n\n\n")
                .expect("two blank rows before the hint");
            assert!(hint.starts_with("  enter to confirm"));
            for (one, two) in [("  ink", ""), ("", "  ink"), ("  ink", "  ink")] {
                let changed = format!("{options}\n{one}\n{two}\n{hint}");
                assert_eq!(changed.lines().count(), frame.lines().count());
                assert!(!proven(&changed), "{changed}");
            }
        }
    }

    #[test]
    fn orgform_the_two_inner_gaps_must_stay_blank_on_both_questions() {
        fn check(frame: &str, proven: impl Fn(&str) -> bool) {
            assert!(proven(frame), "untouched capture: {frame}");
            let (title, rest) = frame.split_once("\n\n").expect("blank after the heading");
            let (body, options) = rest.split_once("\n\n").expect("blank before the options");
            assert!(options.starts_with("    "), "first option: {options}");
            for (one, two) in [("  ink", ""), ("", "  ink"), ("  ink", "  ink")] {
                let changed = format!("{title}\n{one}\n{body}\n{two}\n{options}");
                assert_eq!(changed.lines().count(), frame.lines().count());
                assert!(!proven(&changed), "{changed}");
            }
        }
        for frame in [
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-copy.txt"),
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-copy.txt"),
        ] {
            check(frame, |screen| {
                super::account_form(screen, "claude").is_some()
            });
        }
        for frame in [
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt"),
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"),
        ] {
            check(frame, |screen| {
                super::copy_confirm(screen, "claude").is_some()
            });
        }
    }

    #[test]
    fn orgform_the_account_needs_its_measured_source_and_a_login_without_leading_space() {
        let frame =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-copy.txt");
        assert!(super::account_form(frame, "claude").is_some());
        let other = frame.replace(
            "Started as    another account",
            "Started as    somebody else",
        );
        assert_ne!(other, frame);
        assert!(super::account_form(&other, "claude").is_none());
        // Change the copy option with the login so their equality cannot be the refusal.
        let address = "userxxxxxxxxxxxxxxxxx@example.com";
        assert_eq!(frame.matches(address).count(), 2);
        for login in ["", " userxxxxxxxxxxxxxxxxx@example.com"] {
            let changed = frame.replace(address, login);
            assert_eq!(changed.lines().count(), frame.lines().count());
            assert!(
                super::account_form(&changed, "claude").is_none(),
                "{changed}"
            );
        }
    }

    #[test]
    fn orgform_neither_half_alone_proves_the_wrapped_copy_option() {
        let frame =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-copy.txt");
        let control = super::account_form(frame, "claude").expect("measured wrapped copy");
        assert_eq!(control.selected, control.copy);
        let join = " and\n    continue\n";
        assert_eq!(frame.matches(join).count(), 1);
        for half in [" and\n    reconsider\n", " or\n    continue\n"] {
            let changed = frame.replace(join, half);
            assert_eq!(changed.lines().count(), frame.lines().count());
            assert!(
                super::account_form(&changed, "claude").is_none(),
                "{changed}"
            );
        }
    }

    #[test]
    fn orgform_a_second_question_needs_a_login_starting_at_the_first_cell() {
        let frame =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt");
        let control = super::copy_confirm(frame, "claude").expect("measured second question");
        let address = "userxxxxxxxxxxxxxxxxx@example.com";
        assert_eq!(control.login, address);
        assert_eq!(frame.matches(address).count(), 1);
        for login in ["", " userxxxxxxxxxxxxxxxxx@example.com"] {
            let changed = frame.replace(address, login);
            assert_ne!(changed, frame);
            assert!(
                super::copy_confirm(&changed, "claude").is_none(),
                "{changed}"
            );
        }
    }

    #[test]
    fn orgform_all_four_account_routes_keep_the_three_option_proof() {
        for frame in [
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-claude-to-p-80col.txt"
            ),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-p-to-claude-80col.txt"
            ),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-mic-to-p-80col.txt"
            ),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-p-to-mic-80col.txt"
            ),
        ] {
            let form = super::account_form(frame, "claude").expect("measured account form");
            assert_eq!((form.selected, form.copy), (0, 2));
            let changed = frame.replace("another account", "another organization");
            assert!(super::account_form(&changed, "claude").is_none());
        }
    }

    #[test]
    fn orgform_binds_both_cells_the_fourth_option_and_the_two_measured_breaks() {
        const ADDRESS: &str = "userxxxxxxxxxxxxxxxxx@example.com";
        const COMPANY: &str = " (Example Data Processing Co)";
        let (rule, dialog) = ORG_RESUME.split_once("────").expect("resume rule");
        assert!(rule.contains("weekly limit"));
        // Give even a wrongly joined fourth option room to fit under its rule.
        let wide = format!("────{dialog}").replacen(&"─".repeat(99), &"─".repeat(160), 1);
        let other = "other@example.com";
        let changed = wide.replace(ADDRESS, other);
        let before = super::account_form(&wide, "claude").expect("whole dialog");
        let after = super::account_form(&changed, "claude").expect("same layout, different login");
        assert_ne!(before.body, after.body);
        let target = format!("{ADDRESS}{COMPANY}");
        let fourth = format!("    Continue, and don't ask again for {ADDRESS} →\n    {target}");
        assert!(wide.contains(&fourth));
        for bad in [
            wide.replace("another organization", "another account"),
            wide.replace(&fourth, ""),
            wide.replace(&fourth, &format!("{fourth}\n    Another option")),
            wide.replace("don't ask again", "do not ask again"),
            wide.replace(" →\n    ", " →\n   "),
            wide.replace(" →\n    ", " →\n\n    "),
            wide.replace(&format!("for {ADDRESS}"), &format!("for {other}")),
            wide.replace(
                &format!("→\n    {target}"),
                &format!("→\n    {other}{COMPANY}"),
            ),
            wide.replace(
                &format!("→\n    {target}"),
                &format!("→\n    {ADDRESS} (other)"),
            ),
            wide.replace(
                &format!("Copy to {target}"),
                &format!("Copy to {other}{COMPANY}"),
            ),
            wide.replace(" and continue", " and\n   continue"),
            wide.replace("    Change login", "  ❯ Change login"),
            wide.replace("❯ Exit", "  Exit"),
            wide.replace("❯ Exit", "  Exit")
                .replace("→\n    ", "→\n  ❯ "),
            wide.replace(COMPANY, ""),
            wide.replace(COMPANY, " ()"),
            wide.replace(COMPANY, " Example"),
            wide.replace(&target, &format!("login{COMPANY}")),
            wide.replace(ADDRESS, "another account"),
            wide.replace(ADDRESS, "two words@example.com"),
            wide.replace(ADDRESS, "anonymous"),
            wide.replace("    Copy to ", "    Change login\n    Copy to "),
            wide.replacen(&"─".repeat(160), &"─".repeat(72), 1),
        ] {
            assert_ne!(bad, wide);
            assert!(super::account_form(&bad, "claude").is_none(), "{bad}");
        }
    }

    #[test]
    fn copytitle_the_organization_question_at_every_measured_width() {
        // Claude Code 2.1.358, org-73-first breaks before the arrow, org-76-first
        // before "and continue", org-138-first fits the whole fourth option.
        // Replay the masked login, Copy and final choice with their measured breaks.
        let address = "otherxxxxxxxxxxxxxxxx@example.com";
        let org = "(Exampleorganizationna Corp)";
        let login = format!("{address} {org}");
        let cell = format!("{address}\n  {org}");
        let split = format!("{address} (Exampleorganizationna\n  Corp)");
        let copy = format!("{login} and continue");
        let last = format!("{address} → {login}");
        let arrow = format!("{address} →\n    {login}");
        for width in [
            60, 66, 70, 73, 75, 76, 80, 85, 90, 95, 99, 100, 105, 109, 110, 115, 120, 125, 130,
            132, 135, 138, 140, 145, 150, 160, 167, 180, 200, 220,
        ] {
            let logged = match width {
                60..=73 => &cell,
                75 | 76 => &split,
                _ => &login,
            };
            let third = match width {
                60 | 66 => format!("{address}\n    {org} and continue"),
                70..=75 => format!("{address} (Exampleorganizationna\n    Corp) and continue"),
                76 => format!("{login}\n    and continue"),
                80 | 85 => format!("{login} and\n    continue"),
                _ => copy.clone(),
            };
            let tail = match width {
                60 => format!("\n    {address} →\n    {address}\n    {org}"),
                66 => format!("\n    {address} →\n    {address} (Exampleorganizationna\n    Corp)"),
                70 => format!("\n    {arrow}"),
                73 => format!(" {address}\n    → {login}"),
                75..=105 => format!(" {arrow}"),
                109..=130 => format!(" {address} → {address}\n    {org}"),
                132 | 135 => format!(" {address} → {address} (Exampleorganizationna\n    Corp)"),
                _ => format!(" {last}"),
            };
            let rule = "─".repeat(width);
            let title = format!("{} copytest two ─", "─".repeat(width - 15));
            let frame = format!(
                "{rule}\n  This session belongs to another organization\n\n  Started as    {address}\n  Logged in as  {logged}\n\n  ❯ Exit Claude Code\n    Change login\n    Copy to {third}\n    Continue, and don't ask again for{tail}\n\n\n  enter to confirm · esc to exit\n{title}"
            );
            assert!(
                claude(&frame).is_some_and(|p| p.kind == super::DialogKind::AccountSession),
                "{width}: {frame}"
            );
            let Some(form) = super::account_form(&frame, "claude") else {
                panic!("{width}: {frame}")
            };
            assert_eq!((form.selected, form.copy), (0, 2));
            assert_eq!(form.login, login);
            if width == 60 {
                let marked = frame
                    .replace("❯ Exit Claude Code", "  Exit Claude Code")
                    .replace("    Continue, and", "  ❯ Continue, and");
                assert!(
                    super::account_form(&marked, "claude")
                        .is_some_and(|f| f.selected == 3 && f.copy == 2)
                );
            }
        }
    }

    const COPYTITLE_ACCOUNT: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/claude-2.1.358-claude-to-p-80col.txt"
    );
    const COPYTITLE_ORG: &str = include_str!(
        "../../tests/fixtures/claude-copy-session/copytitle-org-short-120-first-copy.txt"
    );

    fn copytitle_refuse(original: &str, changed: &str) {
        assert!(
            super::account_form(original, "claude").is_some(),
            "{original}"
        );
        assert_ne!(original, changed);
        assert!(
            super::account_form(changed, "claude").is_none(),
            "{changed}"
        );
    }

    #[test]
    fn copytitle_a_second_marker_below_the_account_login_is_no_login() {
        // Copy echoes the entire joined cell, so equality alone cannot refuse it.
        let address = "otherxxxxxxxxxxxxx@example.com";
        let marked = COPYTITLE_ACCOUNT
            .replace(address, &format!("{address} ❯ Change login"))
            .replacen(" ❯ Change login", "\n  ❯ Change login", 1);
        assert_eq!(marked.matches("❯ Change login").count(), 2);
        assert!(marked.contains("\n  ❯ Change login\n"));
        copytitle_refuse(COPYTITLE_ACCOUNT, &marked);
    }

    #[test]
    fn copytitle_a_second_marker_inside_the_company_is_no_login() {
        // Both Copy and the permanent choice echo the parenthesized name.
        let marked = COPYTITLE_ORG
            .replace("(Exampleorganizationna Corp)", "(Team ❯ Change login)")
            .replacen(" ❯ Change login", "\n  ❯ Change login", 1);
        assert_eq!(marked.matches("❯ Change login").count(), 3);
        assert!(marked.contains("\n  ❯ Change login)\n"));
        copytitle_refuse(COPYTITLE_ORG, &marked);
    }

    #[test]
    fn copytitle_exit_stays_whole_on_the_account_question() {
        copytitle_refuse(
            COPYTITLE_ACCOUNT,
            &COPYTITLE_ACCOUNT.replace("Exit Claude Code", "Exit\n    Claude Code"),
        );
    }

    #[test]
    fn copytitle_exit_stays_whole_on_the_organization_question() {
        copytitle_refuse(
            COPYTITLE_ORG,
            &COPYTITLE_ORG.replace("Exit Claude Code", "Exit\n    Claude Code"),
        );
    }

    #[test]
    fn copytitle_change_login_stays_whole_on_the_account_question() {
        copytitle_refuse(
            COPYTITLE_ACCOUNT,
            &COPYTITLE_ACCOUNT.replace("Change login", "Change\n    login"),
        );
    }

    #[test]
    fn copytitle_change_login_stays_whole_on_the_organization_question() {
        copytitle_refuse(
            COPYTITLE_ORG,
            &COPYTITLE_ORG.replace("Change login", "Change\n    login"),
        );
    }

    #[test]
    fn copytitle_the_fourth_option_keeps_every_word_in_order_at_a_break() {
        let first = include_str!(
            "../../tests/fixtures/claude-copy-session/copytitle-org-short-120-first-copy.txt"
        );
        for bad in [
            "otherxxxxxxxxxxxxxxxx@exam\n    ple.com (Exampleorganizationna Corp)",
            "otherxxxxxxxxxxxxxxxx@example.com\n\n    (Exampleorganizationna Corp)",
            "otherxxxxxxxxxxxxxxxx@example.com\n    extra (Exampleorganizationna Corp)",
            "otherxxxxxxxxxxxxxxxx@example.com\n    (Exampleorganizationna)",
            "otherxxxxxxxxxxxxxxxx@example.com\n   (Exampleorganizationna Corp)",
            "otherxxxxxxxxxxxxxxxx@example.com\n  ❯ (Exampleorganizationna Corp)",
        ] {
            let changed = first.replace(
                "→ otherxxxxxxxxxxxxxxxx@example.com\n    (Exampleorganizationna Corp)",
                &format!("→ {bad}"),
            );
            assert_ne!(first, changed);
            assert!(
                super::account_form(&changed, "claude").is_none(),
                "{changed}"
            );
        }
    }

    #[test]
    fn copytitle_a_title_cannot_supply_a_missing_proof_or_revive_a_transcript() {
        let first =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-copy.txt");
        let back =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt");
        let rule = "─".repeat(80);
        let title = format!("{} Example ─", "─".repeat(70));
        for frame in [first, back] {
            let frame = frame.trim_end();
            for tail in [
                format!("─{title}"),
                title.chars().skip(1).collect(),
                format!("{title}\n{title}"),
                format!("{title}\n❯"),
                format!("transcript\n{title}"),
                format!("\n{title}"),
                format!("{} Example x", "─".repeat(70)),
                format!("{}   ─", "─".repeat(76)),
                format!("─── ↑{} Example ─", "─".repeat(65)),
                format!("─── ↓{} Example ─", "─".repeat(65)),
                format!("\n{title}\n  ⏵⏵ bypass permissions on"),
                format!("─{} Example ─\n  status", "─".repeat(69)),
                rule.clone(),
            ] {
                let capture = format!("{frame}\n{tail}\n\n");
                assert!(claude(&capture).is_none(), "{capture}");
                assert!(
                    super::account_form(&capture, "claude").is_none(),
                    "{capture}"
                );
                assert!(
                    super::copy_confirm(&capture, "claude").is_none(),
                    "{capture}"
                );
            }
            // A rule of the right width elsewhere in the transcript is no witness.
            let wrong = frame.replacen(&rule, &"─".repeat(81), 1);
            let capture = format!("{rule}\n{wrong}\n{title}");
            assert!(claude(&capture).is_none(), "{capture}");
            assert!(
                super::account_form(&capture, "claude").is_none(),
                "{capture}"
            );
            assert!(
                super::copy_confirm(&capture, "claude").is_none(),
                "{capture}"
            );
        }
    }

    #[test]
    fn copytitle_a_name_is_never_an_instruction_or_a_question() {
        let first = include_str!(
            "../../tests/fixtures/claude-copy-session/copytitle-org-cut-80-first-copy.txt"
        );
        let back = include_str!(
            "../../tests/fixtures/claude-copy-session/copytitle-org-short-120-second.txt"
        );
        for (frame, hint) in [
            (first, "enter to confirm · esc to exit"),
            (back, "enter to confirm · esc to cancel"),
        ] {
            let (body, _) = frame.trim_end().rsplit_once('\n').unwrap_or_default();
            let (without_hint, _) = body.rsplit_once('\n').unwrap_or_default();
            let width = body.lines().next().unwrap_or_default().chars().count();
            for label in [hint, "❯ Copy to test", "❯ Continue"] {
                let rule = format!(
                    "{} {label} ─",
                    "─".repeat(width - label.chars().count() - 3)
                );
                let capture = format!("{without_hint}\n{rule}");
                assert!(claude(&capture).is_none(), "{capture}");
                assert!(super::account_form(&capture, "claude").is_none());
                assert!(super::copy_confirm(&capture, "claude").is_none());
            }
            let cap = frame.replacen(&"─".repeat(width), &"▔".repeat(width), 1);
            assert!(claude(&cap).is_none(), "{cap}");
            assert!(super::account_form(&cap, "claude").is_none());
            assert!(super::copy_confirm(&cap, "claude").is_none());
        }
    }

    #[test]
    fn copytitle_a_title_belongs_to_the_dialog_only_as_its_last_row() {
        for (first, back) in [
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/copytitle-org-cut-80-first-copy.txt"
                ),
                include_str!(
                    "../../tests/fixtures/claude-copy-session/copytitle-org-cut-80-second.txt"
                ),
            ),
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/copytitle-org-short-120-first-copy.txt"
                ),
                include_str!(
                    "../../tests/fixtures/claude-copy-session/copytitle-org-short-120-second.txt"
                ),
            ),
        ] {
            for frame in [first, back] {
                let Some(prompt) = claude(frame) else {
                    panic!("{frame}")
                };
                assert_eq!(prompt.kind, super::DialogKind::AccountSession);
                assert!(!prompt.question.contains("@example.com"));
                assert!(!prompt.question.contains("copytest"));
                assert!(prompt.trust.is_none() && !prompt.dismiss);
            }
            let Some(form) = super::account_form(first, "claude") else {
                panic!("{first}")
            };
            let Some(confirm) = super::copy_confirm(back, "claude") else {
                panic!("{back}")
            };
            assert_eq!(form.selected, 2);
            assert_eq!(confirm.selected, 1);
            assert_eq!(form.login, confirm.login);
            for frame in [first, back] {
                let (bare, _) = frame.trim_end().rsplit_once('\n').unwrap_or_default();
                if let Some(plain) = super::account_form(bare, "claude") {
                    assert_eq!(plain.body, form.body);
                } else {
                    assert!(
                        super::copy_confirm(bare, "claude")
                            .is_some_and(|plain| plain.body == confirm.body)
                    );
                }
            }
        }
    }

    #[test]
    fn copytitle_twenty_dialog_rows_fit_before_the_title_and_twenty_one_do_not() {
        let first = include_str!(
            "../../tests/fixtures/claude-copy-session/copytitle-org-cut-80-first-copy.txt"
        );
        let back = include_str!(
            "../../tests/fixtures/claude-copy-session/copytitle-org-cut-80-second.txt"
        );
        for (frame, cell) in [
            (first, "  Logged in as  "),
            (back, "  Copy this session to "),
        ] {
            let (block, title) = frame.trim_end().rsplit_once('\n').unwrap_or_default();
            let rows = block.lines().count();
            for lines in [rows + 1, 17, 20, 21] {
                // Synthetic extra wraps. A person still owns this question,
                // even if its exact layout is outside the automatic grammar.
                let wraps = "address\n  ".repeat(lines - rows);
                let wider = block.replacen(cell, &format!("{cell}{wraps}"), 1);
                assert_eq!(wider.lines().count(), lines);
                for capture in [wider.clone(), format!("{wider}\n{title}")] {
                    let prompt = claude(&capture);
                    assert_eq!(
                        prompt.as_ref().map(|p| &p.kind),
                        (lines <= 20).then_some(&super::DialogKind::AccountSession),
                        "{capture}"
                    );
                    if lines > 20 {
                        assert!(super::account_form(&capture, "claude").is_none());
                        assert!(super::copy_confirm(&capture, "claude").is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn orgform_the_second_question_binds_the_login_and_only_the_marker_may_move() {
        for (first, back, yes) in [
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-copy.txt"
                ),
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt"
                ),
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-continue.txt"
                ),
            ),
            (
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-copy.txt"
                ),
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"
                ),
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-continue.txt"
                ),
            ),
        ] {
            let form = super::account_form(first, "claude").expect("measured first question");
            assert_eq!(form.selected, form.copy);
            let held = super::copy_confirm(back, "claude").expect("default on Go Back");
            let moved = super::copy_confirm(yes, "claude").expect("after one Up");
            assert_eq!((held.selected, moved.selected), (1, 0));
            assert_eq!(held.login, form.login);
            assert_eq!(moved.login, form.login);
            assert_eq!(held.body, moved.body);
            for frame in [back, yes] {
                assert!(super::account_form(frame, "claude").is_none());
                assert!(super::copy_confirm(frame, "codex").is_none());
                let prompt = claude(frame).expect("a human must choose");
                assert_eq!(prompt.kind, super::DialogKind::AccountSession);
                assert!(prompt.question.contains("Copy this session to"));
                assert!(!prompt.question.contains("@example.com"));
                assert!(prompt.trust.is_none() && !prompt.dismiss && prompt.warnings.is_empty());
                assert!(super::answer_prompt(frame, "claude").is_some());
                assert_ne!(
                    crate::harness_state::classify(frame, crate::tool::ToolKind::Claude),
                    crate::harness_state::HarnessState::Idle
                );
                let old = format!("{frame}\n{CLAUDE_CHROME}");
                assert!(super::copy_confirm(&old, "claude").is_none());
                assert!(
                    claude(&old)
                        .is_none_or(|prompt| prompt.kind != super::DialogKind::AccountSession)
                );
            }
        }
    }

    #[test]
    fn orgform_no_fragment_or_other_choice_authorizes_a_second_key() {
        let back =
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt");
        let (rule, _) = back.split_once('\n').expect("organization rule");
        for changed in [
            back.replace(rule, "────"),
            back.replace("Copy this session to", "Send this session to"),
            back.replace(")?", ")"),
            back.replace("  (Example", "   (Example"),
            back.replace("  Continuing this", "  Quoting this"),
            back.replace("including\n  the files", "including\n   the files"),
            back.replace(
                "Its organization's admins may",
                "Its organization's admins cannot",
            ),
            back.replace("be able to read it.", "be able to change it."),
            back.replace("    Continue", "    Continue forever"),
            back.replace("  ❯ Go Back", "  ❯ Go Back\n    Another choice"),
            back.replace("  ❯ Go Back", "    Go Back"),
            back.replace("    Continue", "  ❯ Continue"),
            back.replace("  ❯ Go Back", "   ❯ Go Back"),
            back.replace("  ❯ Go Back", "  ❯ Go back"),
            back.replace("Go Back\n\n\n", "Go Back\n\n"),
            back.replace("esc to cancel", "esc to exit"),
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt")
                .replace("with that\n  account.", "with this\n  account."),
        ] {
            assert_ne!(changed, back);
            assert_ne!(
                changed,
                include_str!(
                    "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt"
                )
            );
            assert!(
                super::copy_confirm(&changed, "claude").is_none(),
                "{changed}"
            );
        }
    }

    #[test]
    fn orgform_both_measured_copies_reach_a_ready_branch_composer() {
        for frame in [
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-ready.txt"),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-ready.txt"
            ),
        ] {
            assert!(frame.contains("Copied to ") && frame.contains(" ready (Branch) "));
            assert!(super::answer_prompt(frame, "claude").is_none());
            assert_eq!(
                crate::harness_state::classify(frame, crate::tool::ToolKind::Claude),
                crate::harness_state::HarnessState::Idle
            );
        }
    }

    // DERIVED from the two measured second questions, not extra captures.
    // Reflow only the heading and warning, with the measured two-space inset.
    fn orgform_rewrap(frame: &str, width: usize) -> String {
        let (_, text) = frame.split_once('\n').expect("rule");
        let (heading, rest) = text.split_once("\n\n").expect("heading");
        let (warning, options) = rest.split_once("\n\n").expect("warning");
        let wrap = |block: &str| {
            let mut rows = String::new();
            let mut used = 0;
            for word in block.split_whitespace() {
                let size = word.chars().count();
                if used + 1 + size > width {
                    rows.push('\n');
                    used = 0;
                }
                if used == 0 {
                    rows.push(' ');
                    used = 1;
                }
                rows.push(' ');
                rows.push_str(word);
                used += 1 + size;
            }
            rows
        };
        format!(
            "{}\n{}\n\n{}\n\n{options}",
            if frame.starts_with('─') {
                "─".repeat(width)
            } else {
                "▔".repeat(width)
            },
            wrap(heading),
            wrap(warning)
        )
    }

    #[test]
    fn orgform_whole_words_prove_the_same_question_across_wraps() {
        for measured in [
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-continue.txt"
            ),
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-back.txt"),
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-continue.txt"
            ),
        ] {
            let source = super::copy_confirm(measured, "claude").expect("measured");
            for width in [99, 167] {
                let drawn = orgform_rewrap(measured, width);
                let proof = super::copy_confirm(&drawn, "claude").expect("derived whole-word wrap");
                assert_eq!(proof.login, source.login);
                assert_eq!(proof.selected, source.selected);
                assert_eq!(
                    proof.body.split_whitespace().skip(1).collect::<Vec<_>>(),
                    source.body.split_whitespace().skip(1).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn orgform_a_join_cannot_split_lose_add_or_space_a_word_twice() {
        let drawn = orgform_rewrap(
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-back.txt"),
            99,
        );
        let (start, warning) = drawn.split_once("\n\n").expect("heading");
        let (left, right) = warning.split_once('\n').expect("warning wraps at 99");
        let (head, word) = left.rsplit_once(' ').expect("last word before break");
        let (first, rest) = word.split_at(1);
        for changed in [
            format!("{head} {first}\n  {rest}{right}"),
            format!("{left}\n {right}"),
            format!("{head}\n{right}"),
            format!("{left}\n  {word}{right}"),
        ] {
            let frame = format!("{start}\n\n{changed}");
            assert!(super::copy_confirm(&frame, "claude").is_none(), "{frame}");
        }
    }

    const DECEMBER_ANSWERED_LIMIT: &str = include_str!(
        "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
    );

    #[test]
    fn the_december_answered_limit_books_the_live_footer_below_its_empty_box() {
        let tool = crate::tool::ToolKind::Claude;
        assert!(crate::harness_state::read_frame(DECEMBER_ANSWERED_LIMIT, tool).is_some());
        assert!(crate::harness_state::auto_continue_armed(
            DECEMBER_ANSWERED_LIMIT,
            tool
        ));
        let notice = limit_notice(DECEMBER_ANSWERED_LIMIT, "claude").unwrap_or_default();
        assert!(notice.contains("Usage limit reached"), "{notice}");
        assert!(notice.contains("Dec 23 at 12am"), "{notice}");
        assert_eq!(
            throttle_class(DECEMBER_ANSWERED_LIMIT, "claude"),
            Some(Throttle::LimitReached)
        );
        let rows = super::limit_rows(DECEMBER_ANSWERED_LIMIT, "claude").unwrap_or_default();
        assert!(
            rows.iter()
                .any(|row| row.trim_start().starts_with("⚠ Usage limit reached"))
        );
        assert_eq!(claude(DECEMBER_ANSWERED_LIMIT), None);
        for bin in ["codex", "muse", "opencode", "agy"] {
            assert_eq!(limit_notice(DECEMBER_ANSWERED_LIMIT, bin), None, "{bin}");
        }
    }

    #[test]
    fn the_december_answered_limit_requires_its_live_empty_box_and_no_running_turn() {
        let frame = DECEMBER_ANSWERED_LIMIT;
        let no_limit = |text: &str, why: &str| {
            assert_eq!(limit_notice(text, "claude"), None, "{why}");
            assert_eq!(throttle_class(text, "claude"), None, "{why}");
        };
        let rule = "─".repeat(99);
        assert!(frame.contains(&rule));
        let rows: Vec<&str> = frame.lines().collect();
        let old = format!(
            "{}\n{}\n{}",
            rows[7..9].join("\n"),
            rows[..7].join("\n"),
            rows[9..].join("\n")
        );
        no_limit(
            &old,
            "the warning and armed rows were in history, above the box",
        );
        let draft = frame.replace("❯\u{a0}\n", "❯ unfinished draft\n");
        assert_ne!(draft, frame);
        no_limit(&draft, "there is text in the box");
        let busy = claude_frame("harness-state/claude-busy-167x40.txt");
        let spinner = busy
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!spinner.is_empty());
        let running = frame.replacen(&rule, &format!("{spinner}\n{rule}"), 1);
        assert_eq!(
            crate::harness_state::classify(&running, crate::tool::ToolKind::Claude),
            crate::harness_state::HarnessState::Busy
        );
        no_limit(&running, "a turn is running above the box");
        no_limit(&rows[7..].join("\n"), "footer words alone without any box");
        // The mode row proves the footer. Every row above it can be a person's own status line.
        let own = frame.replace("  🧠", "  a status line of the person 🧠");
        assert_ne!(own, frame);
        assert_eq!(throttle_class(&own, "claude"), Some(Throttle::LimitReached));
        let foreign = frame.replace("  ⏵⏵", "  agent output rather than mode row ⏵⏵");
        assert_ne!(foreign, frame);
        no_limit(&foreign, "no positively recognized footer");
    }

    #[test]
    fn the_december_answered_footer_cannot_hide_a_running_turn_behind_work() {
        let busy = claude_frame("harness-state/claude-busy-167x40.txt");
        let spinner = busy
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!spinner.is_empty());
        let rule = "─".repeat(99);
        let running = DECEMBER_ANSWERED_LIMIT.replacen(
            &rule,
            &format!("{spinner}\n  ⎿  preparing response\n{rule}"),
            1,
        );
        assert_ne!(running, DECEMBER_ANSWERED_LIMIT);
        assert_eq!(limit_notice(&running, "claude"), None, "{running}");
        assert_eq!(throttle_class(&running, "claude"), None, "{running}");
        assert_eq!(super::limit_rows(&running, "claude"), None, "{running}");
    }

    /// The answered footer is a stop proof only under the answer's own cell:
    /// past blank rows, indented wrap rows, then its `⎿` head. A blank break,
    /// prose at column 0 or a marked row in between is another block, a spinner
    /// retained anywhere refuses even where the frame reads no verdict, and the
    /// live footer reader is claude's alone.
    #[test]
    fn the_answered_footer_proves_a_stop_only_under_its_own_cell() {
        let frame = DECEMBER_ANSWERED_LIMIT;
        assert!(super::answered_above_box(frame));
        assert!(super::limit_footer_idle(frame, "claude"));
        let rows: Vec<&str> = frame.lines().collect();
        let with = |at: usize, row: &str| {
            let mut changed = rows.clone();
            changed.insert(at, row);
            changed.join("\n")
        };
        for (at, row, why) in [
            (2, "     ", "a blank break inside the cell"),
            (
                3,
                "prose at column zero",
                "prose between the cell and the box",
            ),
            (
                3,
                "⏺ Running a tool",
                "a marked row between the cell and the box",
            ),
        ] {
            let changed = with(at, row);
            assert!(!super::answered_above_box(&changed), "{why}");
            assert!(!super::limit_footer_idle(&changed, "claude"), "{why}");
        }
        let busy = claude_frame("harness-state/claude-busy-167x40.txt");
        let spinner = busy
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!spinner.is_empty());
        let retained = format!("{spinner}\n{frame}");
        let tool = crate::tool::ToolKind::Claude;
        assert!(super::answered_above_box(&retained));
        assert!(
            !crate::harness_state::read_frame(&retained, tool)
                .is_some_and(|reading| reading.state.is_busy()),
            "the frame itself reads no running turn"
        );
        assert!(!super::limit_footer_idle(&retained, "claude"));
        assert!(crate::harness_state::claude_limit_footer_live(frame, tool));
        for other in [crate::tool::ToolKind::Codex, crate::tool::ToolKind::Muse] {
            assert!(
                !crate::harness_state::claude_limit_footer_live(frame, other),
                "{other:?}"
            );
        }
    }

    /// The December stop joins only its own deeper wrap row, and the selection
    /// counts only on a row that opens `N. `: digits without the dot, or the
    /// dot without digits, open no option.
    #[test]
    fn the_december_stop_and_selection_need_their_own_numbered_rows() {
        let Some(menu) = super::menu_for("claude") else {
            panic!("claude has a limit menu");
        };
        let rows: Vec<&str> = DECEMBER_LIMIT_MENU.lines().collect();
        assert!(rows[6].trim_start().starts_with("❯ 1. Stop and wait"));
        assert_eq!(rows[7].trim(), "reset");
        assert_eq!(rows[10].trim(), "12am");
        let with = |edits: &[(usize, &'static str)]| {
            let mut changed: Vec<&str> = rows.clone();
            for &(at, row) in edits {
                changed[at] = row;
            }
            changed.join("\n")
        };
        assert!(super::limit_menu(DECEMBER_LIMIT_MENU, menu).is_some());
        let unselected = "    1. Stop and wait for limit to";
        for (edits, why) in [
            (vec![(7, "  reset")], "a wrap row no deeper than its option"),
            (
                vec![(6, unselected), (10, "     ❯ 12am")],
                "the glyph on digits without the dot",
            ),
            (
                vec![(6, unselected), (10, "     ❯ . 12am")],
                "the glyph on the dot without digits",
            ),
        ] {
            assert!(super::limit_menu(&with(&edits), menu).is_none(), "{why}");
        }
    }

    /// The account prompt is named only under its own title: the same rule,
    /// options and hint under another heading are no prompt ae measured.
    #[test]
    fn the_account_prompt_needs_its_own_title_under_its_rule() {
        let heading = "  This session belongs to another account";
        assert!(DECEMBER_COPY_SESSION.contains(heading));
        assert!(super::human_prompt_class(DECEMBER_COPY_SESSION, "claude").is_some());
        let other = DECEMBER_COPY_SESSION.replace(heading, "  This session needs a new login");
        assert!(super::human_prompt_class(&other, "claude").is_none());
    }

    /// The menu counts only as the live bottom of the tool's own frame:
    /// anything that quotes it, draws it under another frame, or is another
    /// menu books nothing.
    #[test]
    fn a_limit_menu_books_only_as_the_live_bottom_of_a_claude_capture() {
        let frame = claude_frame("claude-limit-menu/claude-limit-menu-39col.txt");
        let none = |text: &str, why: &str| {
            assert_eq!(limit_notice(text, "claude"), None, "{why}");
            assert_eq!(throttle_class(text, "claude"), None, "{why}");
            assert!(!super::limit_menu_idle(text, "claude"), "{why}");
        };
        // The same words quoted in the transcript above a live composer: the
        // hint row is no longer the last row.
        none(&format!("{frame}\n{CLAUDE_CHROME}\n"), "above a composer");
        none(
            &format!("{frame}\n  ⏵⏵ accept edits on\n"),
            "a row below it",
        );
        // Without the dialog's own rule the words are prose, however they are indented.
        let no_rule: String = frame
            .lines()
            .map(|row| if row.starts_with('─') { "" } else { row })
            .collect::<Vec<_>>()
            .join("\n");
        none(&no_rule, "no rule");
        let quoted: String = frame
            .lines()
            .enumerate()
            .map(|(at, row)| {
                if at >= 3 {
                    format!("⏺ {row}")
                } else {
                    row.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        none(&quoted, "quoted under the response marker");
        // A rule narrower than the widest row, or not drawn in `─`, is not the dialog's frame.
        none(
            &frame.replace(&"─".repeat(39), &"─".repeat(30)),
            "a short rule",
        );
        none(
            &frame.replace(&"─".repeat(39), &"-".repeat(39)),
            "an ASCII rule",
        );
        // A live dialog has one selected option.
        none(&frame.replace("  ❯ 1. Stop", "    1. Stop"), "no selection");
        // Another menu with the same title and hint is not the limit's.
        let other = frame
            .replace(
                "1. Stop and wait for limit to reset",
                "1. Resume the session",
            )
            .replace("3. Switch to usage credits", "3. Start over");
        none(&other, "another menu");
        none(
            &frame.replace("What do you want to do?", "Which model should answer?"),
            "another title",
        );
        none(
            &frame.replace("Enter to confirm · Esc to cancel", "Esc to cancel"),
            "another hint",
        );
        // The folder-trust modal is claude's other dialog and no limit.
        none(
            &claude_frame("claude-trust/claude-trust-modal-80x24.txt"),
            "the trust modal",
        );
        // Only a tool with a measured menu reads one.
        for bin in ["codex", "muse", "opencode", "agy", "gemini", "grok", "x"] {
            assert_eq!(limit_notice(&frame, bin), None, "{bin}");
            assert_eq!(throttle_class(&frame, bin), None, "{bin}");
            assert!(!super::limit_menu_idle(&frame, bin), "{bin}");
        }
    }

    /// A drawn vendor row outranks the menu for the quote, and a turn drawn
    /// above the dialog is a limit still but no stop proof.
    #[test]
    fn a_limit_menu_yields_to_a_drawn_row_and_is_no_stop_proof_over_a_running_turn() {
        let frame = claude_frame("claude-limit-menu/claude-limit-menu-39col.txt");
        let with_row = format!("  ⎿  You've hit your session limit\n\n{frame}");
        assert_eq!(
            limit_notice(&with_row, "claude").as_deref(),
            Some("You've hit your session limit")
        );
        assert!(super::limit_menu_idle(&with_row, "claude"));

        let busy = claude_frame("harness-state/claude-busy-167x40.txt");
        let spinner = busy
            .lines()
            .find(|row| row.starts_with("✻ Enchanting"))
            .unwrap_or_default();
        assert!(!spinner.is_empty(), "the measured busy row");
        let running = frame.replace("✻ Sautéed for 6s · done Tuesday 3:03 PM", spinner);
        assert_eq!(
            limit_notice(&running, "claude").as_deref(),
            Some(LIMIT_MENU_NOTICE),
            "the limit is booked either way"
        );
        assert!(!super::limit_menu_idle(&running, "claude"), "{spinner}");
    }

    /// The menu is no prompt the watchdog names to the human, and none ae
    /// answers: the detector reads it as nothing, so a limit move is never
    /// held as `human-prompt`, and the delivery gate keeps refusing it as an
    /// occupied composer.
    #[test]
    fn the_limit_menu_is_not_a_human_prompt() {
        let frame = claude_frame("claude-limit-menu/claude-limit-menu-39col.txt");
        assert_eq!(claude(&frame), None);
    }

    /// Claude Code 2.1.281's bottom chrome, measured on a live pane
    /// (2026-09-25): the composer's two rules around its prompt, then the
    /// status and mode rows. The status row's content is synthetic.
    const CLAUDE_CHROME: &str = "\
────────────────────────────────────────────────────────────
❯
────────────────────────────────────────────────────────────
  🧠 Opus 5.5 (xhigh)  📁 repo  🌿 main
  ⏵⏵ bypass permissions on (shift+tab to cycle)";

    /// Codex 0.156.1's usage-limit cell, verbatim from a live pane
    /// (2026-09-25): `■` at column 0, `You’ve` with U+2019, and the reset
    /// time on the hard-wrapped row below it.
    const CODEX_BANNER: &str = "\
■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more
credits or try again at Sep 26th, 2026 10:11 AM.";

    /// The rows codex 0.156.1 draws below its last cell, verbatim from the
    /// same pane: two blank rows, the empty composer, a blank row, the footer.
    const CODEX_BOTTOM: &str = "


› Ask Codex to do anything

  gpt-6-astra medium · ~/projects/workspace/ae · main · Context 51% used · weekly 0% left";

    /// Muse 1.2.1's quota banner, verbatim from a live pane (2026-09-14,
    /// 190 columns): `◆` (U+25C6) at column 0, `·` U+00B7, the reset time on
    /// the same row at this width.
    const MUSE_BANNER: &str = "◆ Usage limit reached · /upgrade (https://accountscenter.meta.com/muse_code/?ep=xgrade) for increased limits, or wait for usage to reset at Sep 15 at 12:56 AM";

    /// Muse 1.2.1's per-turn 429 row, verbatim from the same pane: the
    /// `[request_id]` and the server text after `429` vary per turn.
    const MUSE_429: &str = "◆ model failed: API error 429 [request_id=6e434b52-aa01-4a0f-9107-e6e3b61cfaed]: Subscription quota exhausted. Your usage window resets at 2026-09-14T22:56:52Z. (rate_limit_error)";

    /// What muse 1.2.1 draws below its last cell on that pane: the voice
    /// rule, the empty composer, a rule, the status row. Rules trimmed to
    /// the label; the status row's content is synthetic.
    const MUSE_BOTTOM: &str = "── Voice input (⌥ + v to start) ──
❯
────────────────────────────────────────
  muse-spark-1.3 · max · ~/projects/workspace/ae · YOLO";

    /// #189's false positive: a claude seat whose TRANSCRIPT quotes a limit
    /// banner — its own prose, a tool result peeking another seat, a pasted
    /// log — is not a seat at its limit, whichever tool the quote came from.
    #[test]
    fn a_limit_quoted_in_a_claude_transcript_books_nothing() {
        let frame = format!(
            "\
⏺ Bash(peek colead 20)
  ⎿  › ⟦ae:msg from lead⟧
       a synthetic peer message
     {CODEX_BANNER}
       ⎿  You've hit your session limit · resets 3pm
⏺ colead is at its limit: the pane reads You've hit your usage limit, and it
  You've hit your usage limit stays until the reset.
❯ You've hit your usage limit (a pasted log)

{CLAUDE_CHROME}"
        );
        assert_eq!(throttle_class(&frame, "claude"), None);
    }

    /// The same for codex: a quote in a user cell or in command output is
    /// indented, and only codex's own cell draws `■` at column 0.
    #[test]
    fn a_limit_quoted_in_a_codex_transcript_books_nothing() {
        let frame = format!(
            "\
› ■ You've hit your usage limit. Upgrade to Pro to continue
  a pasted log line

• Ran peek colead
  └ {CODEX_BANNER}

• colead reads You've hit your usage limit and will not answer.
{CODEX_BOTTOM}"
        );
        assert_eq!(throttle_class(&frame, "codex"), None);
    }

    /// #189's false negative, the half branch order alone cannot fix: codex
    /// 0.156.1 spells `You’ve` with U+2019, and its own cell must book.
    #[test]
    fn codex_s_own_limit_cell_books_the_limit() {
        let frame = format!(
            "\
› ⟦ae:msg from lead⟧
  a synthetic peer message


{CODEX_BANNER}{CODEX_BOTTOM}"
        );
        assert_eq!(
            throttle_class(&frame, "codex"),
            Some(Throttle::LimitReached)
        );
    }

    /// Claude's own limit message, drawn under its `  ⎿  ` response marker
    /// with a dim hint row below it (claude 2.1.281's own rendering).
    #[test]
    fn claude_s_own_limit_row_books_the_limit() {
        let frame = format!(
            "\
❯ a synthetic prompt
  ⎿  You've hit your session limit · resets 3pm (Europe/Vienna)
     /upgrade to increase your usage limit.

{CLAUDE_CHROME}"
        );
        assert_eq!(
            throttle_class(&frame, "claude"),
            Some(Throttle::LimitReached)
        );
    }

    /// Muse's own quota banner books the limit, on both shapes it draws:
    /// the banner and the per-turn 429 row (muse 1.2.1's own rendering).
    #[test]
    fn muse_s_own_limit_rows_book_the_limit() {
        for row in [MUSE_BANNER, MUSE_429] {
            let frame = format!("❯ a synthetic prompt\n\n{row}\n\n{MUSE_BOTTOM}");
            assert_eq!(
                throttle_class(&frame, "muse"),
                Some(Throttle::LimitReached),
                "{row}"
            );
        }
    }

    /// The same false positive for muse: a quote under the `❯` ornament, a
    /// spinner row sharing the `◆` marker, and the transient `transport
    /// error` sibling are not a seat at its limit.
    #[test]
    fn a_limit_quoted_in_a_muse_transcript_books_nothing() {
        let frame = format!(
            "\
❯ ◆ Usage limit reached · /upgrade (a pasted log)
  ◆ model failed: API error 429 [request_id=9e8f]: quoted
❯ colead reads Usage limit reached and will not answer.
◆ Working (12s · esc to interrupt)
◆ model failed: transport error [net-timeout]:
  timed out waiting for response data (meta stream)

{MUSE_BOTTOM}"
        );
        assert_eq!(throttle_class(&frame, "muse"), None);
    }

    /// #193's false positive: a claude transcript quoting a transient head —
    /// mid-row on its own prose, in a tool result, in a pasted prompt — is not
    /// a throttled seat.
    #[test]
    fn a_transient_quoted_in_a_claude_transcript_books_nothing() {
        let frame = format!(
            "\
⏺ Bash(peek colead 20)
  ⎿  ⏺ API Error: Server is temporarily limiting requests (not your usage limit)
     ⏺ API Error: Repeated 529 Overloaded errors. The API is at capacity
       ■ exceeded retry limit, last status: 429 Too Many Requests
⏺ colead reads API Error: Request rejected (429) and API Error: Overloaded,
  then API Error: 503 Service Unavailable and Anthropic API error.
❯ ⏺ API Error: Server is temporarily limiting requests (a pasted log)

{CLAUDE_CHROME}"
        );
        assert_eq!(throttle_class(&frame, "claude"), None);
    }

    /// The same for codex: only codex's own cell draws `■` at column 0.
    #[test]
    fn a_transient_quoted_in_a_codex_transcript_books_nothing() {
        let frame = format!(
            "\
› ■ rate limit exceeded: a pasted log line
  ■ Selected model is at capacity. Please try a different model.

• Ran peek colead
  └ ■ exceeded retry limit, last status: 503 Service Unavailable
    ■ unexpected status 429 Too Many Requests: busy

• colead reads Rate limit exceeded, RateLimitError and ratelimit_exceeded.
{CODEX_BOTTOM}"
        );
        assert_eq!(throttle_class(&frame, "codex"), None);
    }

    /// No measured error row, no transient: a bare phrase, a status text and
    /// a borrowed claude or codex row book nothing on any other tool.
    #[test]
    fn a_tool_without_a_measured_error_row_books_no_transient() {
        for bin in ["opencode", "gemini", "muse", "agy", "grok", "somethingelse"] {
            for buf in [
                "Server is temporarily limiting requests",
                "RateLimitError",
                "RESOURCE_EXHAUSTED",
                "Quota exceeded",
                "HTTP 429 Too Many Requests",
                "got 503 Service Unavailable",
                "⏺ API Error: Server is temporarily limiting requests (not your usage limit)",
                "■ rate limit exceeded: try again later",
            ] {
                assert_eq!(throttle_class(buf, bin), None, "{bin}: {buf}");
            }
        }
    }

    /// The heads claude 2.1.281 and codex 0.156.1 draw that no old phrase
    /// spelled: the 429 and overload rows book on their own tool's row.
    #[test]
    fn the_newly_measured_transient_heads_book_throttled() {
        for (row, bin) in [
            (
                "⏺ API Error: Request rejected (429) · this may be a temporary capacity issue.",
                "claude",
            ),
            (
                "⏺ API Error: Repeated 529 Overloaded errors. The API is at capacity",
                "claude",
            ),
            ("■ rate limit exceeded: try again later", "codex"),
            (
                "■ Selected model is at capacity. Please try a different model.",
                "codex",
            ),
        ] {
            assert_eq!(throttle_class(row, bin), Some(Throttle::Throttled), "{row}");
        }
    }

    /// Claude's own API error row, wrapped under its glyph above its chrome,
    /// books — `⏺` on macOS, `●` elsewhere — and so does codex's own cell. The
    /// limit half reads first: a transient row NEWER than a notice keeps the
    /// limit.
    #[test]
    fn a_tool_s_own_transient_error_row_books_throttled() {
        for row in [
            "⏺ API Error: Server is temporarily limiting requests (not your usage limit) · this may be\n  \
             a temporary capacity issue. If it persists, check https://status.claude.com.",
            "● API Error: Server is temporarily limiting requests (not your usage limit)",
            "⏺ API Error: 503 Service Unavailable. This is a server-side issue, usually temporary — try\n  \
             again in a moment.",
        ] {
            let frame = format!("❯ a synthetic prompt\n\n{row}\n\n{CLAUDE_CHROME}");
            assert_eq!(
                throttle_class(&frame, "claude"),
                Some(Throttle::Throttled),
                "{row}"
            );
        }
        let codex = format!(
            "› a synthetic message\n\n■ exceeded retry limit, last status: 429 Too Many Requests, \
             request id: req_synthetic{CODEX_BOTTOM}"
        );
        assert_eq!(throttle_class(&codex, "codex"), Some(Throttle::Throttled));
        for (frame, bin) in [
            (
                format!(
                    "  ⎿  You've hit your session limit\n⏺ API Error: Overloaded\n\n{CLAUDE_CHROME}"
                ),
                "claude",
            ),
            (
                format!("■ You’ve hit your usage limit.\n■ rate limit exceeded: x{CODEX_BOTTOM}"),
                "codex",
            ),
        ] {
            assert_eq!(throttle_class(&frame, bin), Some(Throttle::LimitReached));
        }
    }

    /// The transient row counts only inside its window, measured up from the
    /// last non-blank row, like the limit notice.
    #[test]
    fn a_transient_row_counts_only_inside_the_bottom_window() {
        let under = |row: &str, rows: usize| format!("{row}\n{}\n\n", "ink\n".repeat(rows));
        for (bin, row, window) in [
            ("codex", "■ rate limit exceeded: try again later", 16),
            ("claude", "⏺ API Error: Overloaded", 20),
        ] {
            assert_eq!(
                throttle_class(&under(row, window - 1), bin),
                Some(Throttle::Throttled),
                "{bin}: the window's top row"
            );
            assert_eq!(
                throttle_class(&under(row, window), bin),
                None,
                "{bin}: one row above the window"
            );
        }
    }

    /// The marker is column-exact, and the text after it STARTS with a head:
    /// the head decides, so a bare status text, a 500 and codex's high-demand
    /// cell book nothing.
    #[test]
    fn a_transient_row_is_column_exact_and_starts_with_its_head() {
        for (row, bin, books) in [
            ("⏺ API Error: Overloaded", "claude", true),
            ("● API Error: Overloaded", "claude", true),
            (" ⏺ API Error: Overloaded", "claude", false),
            (
                "⏺ The row reads API Error: Server is temporarily limiting requests",
                "claude",
                false,
            ),
            ("⏺ Anthropic API errors are retried", "claude", false),
            ("⏺ 429 Too Many Requests", "claude", false),
            (
                "⏺ API Error: 500 Internal Server Error. This is a server-side issue, usually \
                 temporary — try again in a moment.",
                "claude",
                false,
            ),
            ("■ rate limit exceeded: x", "codex", true),
            ("  ■ rate limit exceeded: x", "codex", false),
            ("■ Failed: rate limit exceeded", "codex", false),
            ("■ 503 Service Unavailable", "codex", false),
            (
                "■ We’re currently experiencing high demand, which may cause temporary errors.",
                "codex",
                false,
            ),
        ] {
            assert_eq!(shows_throttle(row, bin), books, "{row:?}");
        }
    }

    /// The container as APPEND ORDER gives it: oldest first, the way every
    /// caller must hand it over.
    fn log(lines: &[&str]) -> Vec<Event> {
        lines.iter().map(|line| event(line)).collect()
    }

    #[test]
    fn the_newest_relevant_event_wins_and_unrelated_ones_are_stepped_over() {
        let events = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"working"}"#,
            r#"{"ts":"2026-08-29T04:00:01Z","actor":"opus5:builder","action":"state","ref":"waiting-user","summary":"review"}"#,
            r#"{"ts":"2026-08-29T04:00:02Z","actor":"gpt56sol:colead","action":"memo","ref":"arch"}"#,
            r#"{"ts":"2026-08-29T04:00:03Z","actor":"fable5:lead","action":"state","ref":"working"}"#,
        ]);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("the declaration is relevant");
        assert!(found.is_own, "it is the seat's own record");
        assert_eq!(found.event.reference.as_deref(), Some("waiting-user"));
        assert!(!found.looked_past_nudge, "no nudge was walked past");
    }

    #[test]
    fn the_look_back_is_unbounded() {
        // A quiet state stays valid until a NEWER event FOR THIS AGENT arrives,
        // however much unrelated traffic follows it.
        let mut lines = vec![
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"blocked","summary":"dep"}"#,
        ];
        let filler =
            r#"{"ts":"2026-08-29T04:00:01Z","actor":"someone:else","action":"memo","ref":"t"}"#;
        lines.extend(std::iter::repeat_n(filler, 500));
        let events = log(&lines);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("500 unrelated events do not end the walk");
        assert_eq!(found.event.reference.as_deref(), Some("blocked"));
    }

    #[test]
    fn all_three_relevance_forms_are_matched() {
        let own = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"done"}"#,
        ]);
        let targeted = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"fable5:lead","action":"send","target":"opus5:builder","summary":"hi"}"#,
        ]);
        let cross_session = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"fable5:lead","action":"send","target":"@aerewrite:opus5:builder","summary":"hi"}"#,
        ]);
        for (events, form) in [
            (&own, "actor"),
            (&targeted, "target"),
            (&cross_session, "@session:agent target"),
        ] {
            assert!(
                latest_relevant_event(events, "aerewrite", "main", "opus5:builder").is_some(),
                "the {form} form is relevant"
            );
        }
        // A different session's spelling of the same name is NOT this agent's.
        assert!(
            latest_relevant_event(&cross_session, "other", "main", "opus5:builder").is_none(),
            "the cross-session form is keyed to the session"
        );
        // Nothing mentioning the agent at all.
        let unrelated = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"fable5:lead","action":"send","target":"gpt56sol:colead"}"#,
        ]);
        assert!(latest_relevant_event(&unrelated, "aerewrite", "main", "opus5:builder").is_none());
    }

    /// A rename-back history must not let one incarnation's event stand in for
    /// another's: alpha declares `waiting-agent`, the session lives as beta
    /// (the SAME display actor declares `working` there), and it comes back as
    /// alpha. Relevance is judged by the ROUTING KEY, so beta's declaration is
    /// neither alpha's news nor alpha's currency proof — the read side and the
    /// daemon must select alpha's own declaration, together.
    #[test]
    fn relevance_is_routing_aware_so_a_rename_back_cannot_borrow_another_incarnations_event() {
        let events = log(&[
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"lead","action":"state","ref":"waiting-agent","summary":"on colead","actor_slot":"main","actor_session":"alpha"}"#,
            r#"{"ts":"2026-09-13T08:10:00Z","actor":"lead","action":"state","ref":"working","actor_slot":"main","actor_session":"beta"}"#,
        ]);
        let found = latest_relevant_event(&events, "alpha", "main", "lead")
            .expect("alpha's declaration is relevant to alpha");
        assert!(found.is_own);
        assert!(!found.looked_past_nudge);
        assert_eq!(
            found.event.reference.as_deref(),
            Some("waiting-agent"),
            "beta's `working` belongs to another incarnation; alpha's own \
             declaration is the newest relevant event"
        );
    }

    /// The case the rename-back test structurally cannot see: routing is
    /// CORRECT and the actor DISPLAY is stale (a rename-style display that no
    /// longer matches the roster reference). The owner says "own"; a display
    /// re-derivation would say "inbound"; the verdict travels with the record
    /// so the classifier cannot make the weaker call.
    #[test]
    fn a_stale_display_actor_never_becomes_inbound_news() {
        let events = log(&[
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"old-lead","action":"state","ref":"waiting-agent","summary":"on colead","actor_slot":"main","actor_session":"live"}"#,
        ]);
        let found = latest_relevant_event(&events, "live", "main", "lead")
            .expect("the routing key says this seat");
        assert!(
            found.is_own,
            "routing wins over a stale display, as `event_is_actor` says"
        );
        assert_eq!(
            quiet_reason(&found),
            Some(QuietKind::WaitingAgent),
            "and the classifier consumes that verdict instead of re-deriving"
        );
    }

    #[test]
    fn a_declaration_and_the_nudge_answering_it_in_the_same_second_both_survive() {
        // Second-resolution timestamps make these two compare EQUAL, so a
        // ts-bounded look-back would skip the declaration along with the nudge.
        let events = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"waiting-user","summary":"review"}"#,
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"watchdog","action":"nudge","target":"opus5:builder","summary":"idle 15m"}"#,
        ]);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("the declaration is underneath the nudge");
        assert_eq!(found.event.reference.as_deref(), Some("waiting-user"));
        assert!(found.looked_past_nudge, "a nudge WAS walked past");
        // And the two halves compose the way the daemon will use them.
        assert_eq!(
            quiet_reason(&found),
            Some(QuietKind::WaitingUser),
            "the nudge must not break the hold it was asking about"
        );
    }

    #[test]
    fn however_many_nudges_are_stacked_up_the_walk_consumes_them() {
        let mut lines = vec![
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"done","summary":"shipped"}"#,
        ];
        let nudge = r#"{"ts":"2026-08-29T04:05:00Z","actor":"watchdog","action":"nudge","target":"opus5:builder"}"#;
        lines.extend(std::iter::repeat_n(nudge, 5));
        let events = log(&lines);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("the done is under five nudges");
        assert_eq!(found.event.action, "done");
        assert!(found.is_own && found.looked_past_nudge);
        // Done is the ONE kind a walked-past nudge clears.
        assert_eq!(quiet_reason(&found), None);
    }

    #[test]
    fn only_the_watchdogs_own_nudges_are_walked_past() {
        // A watchdog ALERT is walked past without a footprint: the watchdog
        // is neither the seat nor the human.
        let alerted = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"done"}"#,
            r#"{"ts":"2026-08-29T04:05:00Z","actor":"watchdog","action":"alert","target":"opus5:builder","summary":"stale"}"#,
        ]);
        let found = latest_relevant_event(&alerted, "aerewrite", "main", "opus5:builder")
            .expect("the declaration is relevant");
        assert_eq!(found.event.action, "state");
        assert!(found.is_own);
        assert!(!found.looked_past_nudge);
        assert_eq!(quiet_reason(&found), Some(QuietKind::Done));
        // A `nudge` from a PEER is not the watchdog's, and is news to done.
        let peer = log(&[
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"done"}"#,
            r#"{"ts":"2026-08-29T04:05:00Z","actor":"fable5:lead","action":"nudge","target":"opus5:builder"}"#,
        ]);
        let found = latest_relevant_event(&peer, "aerewrite", "main", "opus5:builder")
            .expect("the peer event is relevant");
        assert_eq!(found.event.actor, "fable5:lead");
        assert!(!found.is_own, "a peer writing to the seat is inbound");
        assert!(!found.looked_past_nudge);
        assert_eq!(
            quiet_reason(&found),
            None,
            "a peer writing to a done agent is news, and news ends done"
        );
    }

    #[test]
    fn a_log_of_nothing_but_nudges_selects_nothing() {
        let events = log(&[
            r#"{"ts":"2026-08-29T04:05:00Z","actor":"watchdog","action":"nudge","target":"opus5:builder"}"#,
        ]);
        assert!(latest_relevant_event(&events, "aerewrite", "main", "opus5:builder").is_none());
        assert!(latest_relevant_event(&[], "aerewrite", "main", "opus5:builder").is_none());
    }

    #[test]
    fn selection_follows_append_order_even_when_the_timestamps_disagree() {
        // The ONE property that a ts-ordered implementation would get wrong while
        // every other test still passed: the newest APPENDED event carries an
        // OLDER timestamp than the one before it (clock skew, or a container
        // stitched from two generations).
        let events = log(&[
            r#"{"ts":"2026-08-29T04:09:00Z","actor":"opus5:builder","action":"state","ref":"done"}"#,
            r#"{"ts":"2026-08-29T04:00:00Z","actor":"fable5:lead","action":"ask","ref":"ae-1","target":"opus5:builder","summary":"answered"}"#,
        ]);
        let found = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .expect("something is relevant");
        assert_eq!(
            found.event.actor, "fable5:lead",
            "the LAST APPENDED relevant event wins, whatever its ts says"
        );
    }

    /// One record the table below stamps after every declaration it makes:
    /// the seat's own when `actor` is the seat, else one addressed to it.
    fn after_declaration(actor: &str, action: &str, extra: &str) -> String {
        let routing = if actor == "opus5:builder" {
            r#""actor_slot":"main","actor_session":"aerewrite""#
        } else {
            r#""target":"opus5:builder","target_slot":"main","target_session":"aerewrite""#
        };
        format!(
            r#"{{"ts":"2026-08-29T04:05:00Z","actor":"{actor}","action":"{action}",{routing}{extra}}}"#
        )
    }

    /// Whether the seat's `state` declaration is still current after `record`:
    /// the walk's verdict, and — for a record [`ends_quiet`] judges — the
    /// episode fold's, which must agree with it.
    fn stands_after(state: &str, record: &str, fold: bool) -> bool {
        let own_ask = r#"{"ts":"2026-08-29T03:59:00Z","actor":"opus5:builder","action":"ask","ref":"ae-1","target":"colead","actor_slot":"main","actor_session":"aerewrite"}"#;
        let own_review = r#"{"ts":"2026-08-29T03:59:10Z","actor":"opus5:builder","action":"review","ref":"review-1","target":"colead","actor_slot":"main","actor_session":"aerewrite"}"#;
        // Another seat's ask: a reply to it is no answer to this seat.
        let peers_ask = r#"{"ts":"2026-08-29T03:59:30Z","actor":"colead","action":"ask","ref":"ae-9","target":"lead"}"#;
        let declaration = format!(
            r#"{{"ts":"2026-08-29T04:00:00Z","actor":"opus5:builder","action":"state","ref":"{state}","actor_slot":"main","actor_session":"aerewrite"}}"#
        );
        let events = log(&[own_ask, own_review, peers_ask, &declaration, record]);
        let current = latest_relevant_event(&events, "aerewrite", "main", "opus5:builder")
            .is_some_and(|found| {
                declaration_current(&found) && found.event.declared_state() == Some(state)
            });
        if fold {
            let now = Timestamp::parse("2026-08-29T04:05:30Z").expect("test time");
            let (session, slot, agent, launch) =
                ("aerewrite", "main", "opus5:builder", Some("launch-1"));
            let episode = match state {
                "done" => {
                    done_progress(&events, session, slot, agent, launch, now, 60, 2)
                        != DoneProgress::None
                }
                "waiting-agent" | "blocked" => {
                    let want = if state == "blocked" {
                        WaitState::Blocked
                    } else {
                        WaitState::WaitingAgent
                    };
                    wait_progress(&events, session, slot, agent, launch, now, 60, 2, want)
                        != WaitProgress::None
                }
                _ => current,
            };
            assert_eq!(episode, current, "{state} after {record}: fold vs walk");
        }
        current
    }

    /// T1: every record a quiet seat can see after its declaration, against
    /// every quiet state, both ways. `ends` reads done, waiting-user,
    /// waiting-agent, blocked; `fold` marks the records [`ends_quiet`] judges,
    /// where the episode fold must agree — the watchdog's challenge footprints
    /// keep their own episode rules (#144), so only the walk is pinned there.
    #[test]
    fn what_ends_each_quiet_state_is_one_table() {
        const STATES: [&str; 4] = ["done", "waiting-user", "waiting-agent", "blocked"];
        for (record, ends, fold) in &quiet_rows() {
            for (state, ends) in STATES.iter().zip(ends) {
                assert_eq!(
                    stands_after(state, record, *fold),
                    !ends,
                    "{state} after {record}"
                );
            }
        }
    }

    /// The two rows about an unsubmitted paste are no news to a seat: they end
    /// no declaration, move no proof fold, and the walk steps past them.
    #[test]
    fn a_paste_diagnostic_is_no_news_to_a_quiet_seat() {
        for action in [
            crate::tracked::RECEIPT_ACTION,
            crate::tracked::RESUBMIT_ACTION,
        ] {
            for actor in ["lead", "opus5:builder", super::WATCHDOG_ACTOR] {
                let record = after_declaration(actor, action, "");
                for state in ["done", "waiting-user", "waiting-agent", "blocked"] {
                    assert!(stands_after(state, &record, true), "{state}: {record}");
                }
                let alone = log(&[&record]);
                assert!(
                    latest_relevant_event(&alone, "aerewrite", "main", "opus5:builder").is_none(),
                    "{record}"
                );
            }
        }
    }

    /// `is_informational` holds its own contract, not only its callers':
    /// a watchdog record is never information, even one spelled like a send,
    /// and a birth-family record never is either.
    #[test]
    fn a_watchdog_record_is_never_information_whatever_its_action() {
        let record = |actor: &str, action: &str| {
            Event::parse_line(&format!(
                r#"{{"ts":"2026-11-07T00:00:00Z","actor":"{actor}","action":"{action}"}}"#
            ))
            .expect("fixture")
        };
        assert!(super::is_informational(&record("peer", "send"), false));
        assert!(!super::is_informational(
            &record(super::WATCHDOG_ACTOR, "send"),
            false
        ));
        assert!(!super::is_informational(
            &record(super::WATCHDOG_ACTOR, "memo"),
            true
        ));
    }

    /// T1's rows: a record, whether it ends done, waiting-user, waiting-agent
    /// and blocked, and whether the episode fold is pinned beside the walk.
    fn quiet_rows() -> Vec<(String, [bool; 4], bool)> {
        const DONE_ONLY: [bool; 4] = [true, false, false, false];
        let me = "opus5:builder";
        let judged = [
            (me, "state", r#","ref":"working""#, [true; 4]),
            // #225 / F576 (lead ruling D4): the seat's own information
            // leaves done standing; its own ask does not.
            (me, "memo", r#","ref":"arch""#, [false; 4]),
            (me, "send", r#","target":"colead""#, [false; 4]),
            (me, "ask", r#","ref":"ae-2","target":"colead""#, DONE_ONLY),
            (me, "reply", r#","ref":"ae-7","target":"lead""#, [false; 4]),
            ("lead", "send", r#","ref":"ae-8""#, [false; 4]),
            (
                "lead",
                "reply",
                r#","ref":"ae-1""#,
                [true, false, true, false],
            ),
            ("lead", "reply", r#","ref":"ae-9""#, DONE_ONLY),
            (
                "lead",
                "reply",
                r#","ref":"review-1""#,
                [true, false, true, false],
            ),
            ("telegram:42", "send", "", [true; 4]),
            ("discord:42", "send", "", [true; 4]),
            ("ae:compact:0199c0de", "ask", r#","ref":"ae-3""#, DONE_ONLY),
            // The console wakes a seat only by an ask it recorded to it —
            // unconfirmed included — and nothing else it writes is news.
            ("console:local", "ask", r#","ref":"ae-5""#, [true; 4]),
            (
                "console:local",
                "ask",
                r#","ref":"ae-6","summary":"[unconfirmed] hi""#,
                [true; 4],
            ),
            (
                "console:local",
                "delivery-abandoned",
                r#","ref":"ae-4""#,
                [false; 4],
            ),
            ("console:local", "cancel", r#","ref":"ae-5""#, [false; 4]),
            ("console:local", "send", "", [false; 4]),
            ("console:x", "ask", r#","ref":"ae-3""#, DONE_ONLY),
            // onecard: the orchestrator's relay leaves a question to the human
            // open, with the owner's words in it or without. It ends a wait on
            // an agent: it can carry the ruling that the seat waits for.
            (
                "console:local",
                "ask",
                r#","ref":"ae-10","relay_origin":"0199c0de-9876-4890-abcd-ef0123456799","relay_mode":"attested""#,
                [true, false, true, false],
            ),
            (
                "console:local",
                "ask",
                r#","ref":"ae-11","relay_origin":"0199c0de-9876-4890-abcd-ef0123456799","relay_mode":"bound""#,
                [true, false, true, false],
            ),
            (
                "console:local",
                "ask",
                r#","ref":"ae-12","relay_origin":"0199c0de-9876-4890-abcd-ef0123456799","relay_mode":"interim""#,
                [true, false, true, false],
            ),
        ];
        let blocked_tag = r#","ref":"launch-1","summary":"blocked confirmation 1/2""#;
        let footprints = [
            ("nudge", "", DONE_ONLY),
            (
                "done-challenge",
                r#","ref":"launch-1""#,
                [false, true, true, true],
            ),
            ("wait-challenge", blocked_tag, [true, true, false, false]),
            (
                "delivery-abandoned",
                blocked_tag,
                [false, true, false, false],
            ),
        ];
        let mut rows: Vec<(String, [bool; 4], bool)> = judged
            .iter()
            .map(|(actor, action, extra, ends)| {
                (after_declaration(actor, action, extra), *ends, true)
            })
            .collect();
        rows.extend(footprints.iter().map(|(action, extra, ends)| {
            (after_declaration("watchdog", action, extra), *ends, false)
        }));
        // Every other peer delivery, and the brief records its spawner writes.
        for action in [
            "ask",
            "review",
            "interrupt",
            "brief-delivered",
            "brief-gave-up",
        ] {
            rows.push((
                after_declaration("lead", action, r#","ref":"ae-8""#),
                DONE_ONLY,
                true,
            ));
        }
        rows.extend(watchdog_records_without_footprint());
        rows.extend(console_asks_elsewhere());
        rows
    }

    #[test]
    fn a_keyless_record_under_a_name_ae_owns_is_no_seats_activity() {
        // The shared routing rule: a routing key decides; a keyless record is
        // judged by its display name, except a name ae reserves. Spawn refuses
        // `ae`, `human` and `watchdog` since 2026-10-24, so only a seat from
        // before that could carry one, and the daemon and its senders write
        // keyless records under them with any action, today's and tomorrow's.
        let line = |actor: &str, action: &str, keys: &str| {
            event(&format!(
                r#"{{"ts":"2026-11-15T00:00:00Z","actor":"{actor}","action":"{action}"{keys}}}"#
            ))
        };
        let keyed = r#","actor_slot":"spawned.0","actor_session":"s""#;
        let own =
            |event: &Event, slot: &str, agent: &str| super::event_is_actor(event, "s", slot, agent);
        for actor in ["watchdog", "ae", "human"] {
            for action in [
                "state",
                "dead-notice",
                "nudge",
                "delivery-abandoned",
                "next",
            ] {
                assert!(
                    !own(&line(actor, action, ""), "spawned.0", actor),
                    "{actor} {action}"
                );
            }
            // A pane's routing key still decides, whatever the name.
            assert!(own(&line(actor, "state", keyed), "spawned.0", actor));
        }
        // Every other name keeps the legacy fallback, and another seat's slot
        // is still not this one.
        assert!(own(&line("worker", "state", ""), "spawned.0", "worker"));
        assert!(!own(&line("worker", "state", ""), "spawned.1", "parent"));
        assert!(own(&line("worker", "nudge", keyed), "spawned.0", "worker"));
    }

    /// T1's rows for every record the watchdog writes about the seat that is
    /// no footprint.
    fn watchdog_records_without_footprint() -> Vec<(String, [bool; 4], bool)> {
        [
            "alert",
            "alert-cleared",
            "dead-cleared",
            "dead-notice",
            "pane-back",
            "human-prompt",
            "human-prompt-cleared",
            "limit",
            "throttled",
            "throttle-cleared",
            "recover",
            super::SWEEP_NUDGE_ACTION,
            crate::quota::action::ADVISORY,
            crate::quota::action::ADVISORY_DROPPED,
            crate::quota::action::CHECKPOINT,
            crate::quota::action::CHECKPOINT_DROPPED,
        ]
        .into_iter()
        .map(|action| (after_declaration("watchdog", action, ""), [false; 4], true))
        .collect()
    }

    /// T1's rows for a console ask to ANOTHER seat: no news to this one,
    /// confirmed or not.
    fn console_asks_elsewhere() -> Vec<(String, [bool; 4], bool)> {
        ["hi", "[unconfirmed] hi"]
            .iter()
            .map(|summary| {
                let record = format!(
                    r#"{{"ts":"2026-08-29T04:05:00Z","actor":"console:local","action":"ask","target":"colead","target_slot":"worker.0","target_session":"aerewrite","ref":"ae-5","summary":"{summary}"}}"#
                );
                (record, [false; 4], true)
            })
            .collect()
    }

    /// T1's footprint rows, by position: a challenge footprint OLDER than the
    /// declaration never counts, and one NEWER counts even when the walk had
    /// to step past a record the wait outlives to reach the declaration.
    #[test]
    fn a_footprint_counts_only_between_the_declaration_and_now() {
        let crossed = r#"{"ts":"2026-08-29T03:58:00Z","actor":"watchdog","action":"done-challenge","target":"opus5:builder","ref":"launch-1","target_slot":"main","target_session":"aerewrite"}"#;
        let peer = r#"{"ts":"2026-08-29T04:05:00Z","actor":"lead","action":"send","target":"opus5:builder","target_slot":"main","target_session":"aerewrite"}"#;
        let current = |lines: &[&str]| {
            latest_relevant_event(&log(lines), "aerewrite", "main", "opus5:builder")
                .is_some_and(|found| declaration_current(&found))
        };
        assert!(current(&[crossed, BLOCKED_0, peer]));
        let newer = crossed.replace("03:58:00", "04:02:00");
        assert!(!current(&[BLOCKED_0, &newer, peer]));
    }

    /// T5 (#115): a `waiting-user` outlives the seat's own chasing and its
    /// peers' traffic together, and only the human or the seat ends it.
    #[test]
    fn a_waiting_user_outlives_its_own_chasing_and_its_peers() {
        let me = "opus5:builder";
        let own_reply = after_declaration(me, "reply", r#","ref":"ae-7","target":"lead""#);
        let own_send = after_declaration(me, "send", r#","target":"lead""#);
        let peer = after_declaration("lead", "send", "");
        let nudge = after_declaration("watchdog", "nudge", "");
        let mut lines = vec![DECL_USER, &own_reply, &peer, &own_send, &nudge, &peer];
        let reason = |lines: &[&str]| {
            latest_relevant_event(&log(lines), "aerewrite", "main", me)
                .and_then(|found| quiet_reason(&found))
        };
        assert_eq!(reason(&lines), Some(QuietKind::WaitingUser));
        let human = after_declaration("telegram:42", "send", "");
        lines.push(&human);
        assert_eq!(reason(&lines), None, "the human answered");
        lines.pop();
        let working = after_declaration(me, "state", r#","ref":"working""#);
        lines.push(&working);
        assert_eq!(reason(&lines), None, "the seat moved on");
    }

    /// P1: the watchdog's newest delivery that may have reached the pane — any
    /// painting action, confirmed or not, addressed to this seat. A challenge
    /// refused before its paste, an abandoned delivery, a watchdog record that
    /// delivers nothing, a peer's send and another seat's nudge are not one.
    #[test]
    fn the_last_watchdog_delivery_is_only_what_may_have_reached_the_pane() {
        let me = "opus5:builder";
        let last = |record: &str| {
            let events = log(&[DECL_USER, record]);
            super::last_watchdog_delivery(&events, "aerewrite", "main", me)
                .map(|found| found.to_string())
        };
        let painted = Some("2026-08-29T04:05:00Z".to_owned());
        for action in [
            "nudge",
            super::SWEEP_NUDGE_ACTION,
            super::DESK_TICK_ACTION,
            "done-challenge",
            "wait-challenge",
            crate::quota::action::ADVISORY,
            crate::quota::action::CHECKPOINT,
        ] {
            let record = after_declaration("watchdog", action, r#","summary":"[unconfirmed] x""#);
            assert_eq!(last(&record), painted, "{action}");
        }
        let refused = format!(
            r#","summary":"[unconfirmed] blocked confirmation 1/2{}dead pane""#,
            crate::send::REFUSED_PRE_PASTE
        );
        for record in [
            after_declaration("watchdog", "wait-challenge", &refused),
            after_declaration("watchdog", crate::tracked::ABANDONED_ACTION, ""),
            after_declaration("watchdog", "alert", ""),
            after_declaration("lead", "send", ""),
            after_declaration("watchdog", "nudge", "")
                .replace(r#""target_slot":"main""#, r#""target_slot":"spawned.1""#),
        ] {
            assert_eq!(last(&record), None, "{record}");
        }
    }

    /// The one quiet-period wake paints, delivered or unconfirmed; refused
    /// before its paste it does not. Its `quiet-expired` receipt and a
    /// `quiet-wake-held` record deliver nothing and never paint.
    #[test]
    fn the_quiet_wake_paints_and_its_records_do_not() {
        use super::quietbound::{DUE_ACTION, HELD_ACTION, WAKE_ACTION};
        let me = "opus5:builder";
        let last = |record: &str| {
            let events = log(&[DECL_USER, record]);
            super::last_watchdog_delivery(&events, "aerewrite", "main", me)
                .map(|found| found.to_string())
        };
        let painted = Some("2026-08-29T04:05:00Z".to_owned());
        for summary in [
            r#","summary":"working until 2026-08-29T04:05:00Z expired: job""#,
            r#","summary":"[unconfirmed] working until 2026-08-29T04:05:00Z expired: job""#,
        ] {
            let record = after_declaration("watchdog", WAKE_ACTION, summary);
            assert_eq!(last(&record), painted, "{summary}");
        }
        let refused = format!(
            r#","summary":"[unconfirmed] working until x expired: job{}busy""#,
            crate::send::REFUSED_PRE_PASTE
        );
        for record in [
            after_declaration("watchdog", WAKE_ACTION, &refused),
            after_declaration("watchdog", DUE_ACTION, r#","summary":"working until x""#),
            after_declaration("watchdog", HELD_ACTION, r#","summary":"working until x""#),
            after_declaration("lead", WAKE_ACTION, ""),
        ] {
            assert_eq!(last(&record), None, "{record}");
        }
    }

    /// An owner-configured wake turn paints, delivered or unconfirmed; refused
    /// before its paste it does not. Its slot claim and its skip record
    /// deliver nothing and never paint.
    #[test]
    fn the_scheduled_wake_paints_and_its_claim_and_skip_do_not() {
        use super::schedwake::{DUE_ACTION, SKIP_ACTION, WAKE_ACTION};
        let me = "opus5:builder";
        let last = |record: &str| {
            let events = log(&[DECL_USER, record]);
            super::last_watchdog_delivery(&events, "aerewrite", "main", me)
                .map(|found| found.to_string())
        };
        let painted = Some("2026-08-29T04:05:00Z".to_owned());
        for summary in [
            r#","summary":"rounds slot 2026-08-29T06:00 wake turn""#,
            r#","summary":"[unconfirmed] rounds slot 2026-08-29T06:00 wake turn""#,
        ] {
            let record = after_declaration("watchdog", WAKE_ACTION, summary);
            assert_eq!(last(&record), painted, "{summary}");
        }
        let refused = format!(
            r#","summary":"[unconfirmed] rounds slot x wake turn{}busy""#,
            crate::send::REFUSED_PRE_PASTE
        );
        for record in [
            after_declaration("watchdog", WAKE_ACTION, &refused),
            after_declaration("watchdog", DUE_ACTION, r#","summary":"rounds slot x""#),
            after_declaration("watchdog", SKIP_ACTION, r#","summary":"rounds slot x""#),
            after_declaration("lead", WAKE_ACTION, ""),
        ] {
            assert_eq!(last(&record), None, "{record}");
        }
    }

    /// The delivered wake leaves no footprint: alone on its line and behind a
    /// held raw envelope. Ordinary prose with the wake's opener stays, and so
    /// does an envelope the wake does not follow.
    #[test]
    fn the_quiet_filter_strips_the_wake_and_keeps_prose_with_its_opener() {
        use super::quietbound::wake_text;
        let until = Timestamp::parse("2026-08-29T13:30:00Z").expect("test time");
        let wake = wake_text(until, "hp gate; log .local/x/gate.log");
        assert_eq!(quiet_filter(&format!("{wake}\n")), "");
        let envelope = crate::provenance::peer(super::WATCHDOG_ACTOR);
        assert_eq!(quiet_filter(&format!("{envelope}\n{wake}\n")), "");
        assert_eq!(
            quiet_filter(&format!("{envelope}\nplain output\n")),
            format!("{envelope}\nplain output\n")
        );
        for prose in [
            "Quiet period over: you declared working until lunch.",
            "Quiet period over: you declared working until 13:30Z: \"job\". Done.",
            &format!("> {wake}"),
        ] {
            assert_eq!(quiet_filter(&format!("{prose}\n")), format!("{prose}\n"));
        }
    }

    /// The bounded declaration's echo is the state echo too, in every captured
    /// rendering; a near miss stays output.
    #[test]
    fn the_bounded_working_echo_is_stripped_like_the_plain_one() {
        for echo in [
            "Marked lead working until 13:30Z: hp gate",
            "  └ Marked lead working until 13:30Z: hp gate",
            "⏺ [12:00] Done — output: Marked lead working until 13:30Z: hp gate",
        ] {
            assert_eq!(quiet_filter(&format!("{echo}\n")), "", "{echo}");
        }
        for kept in [
            "Marked lead working until lunch: hp gate",
            "Marked lead working until 1:30Z: hp gate",
            "Marked lead working until 13:30Z hp gate",
        ] {
            assert_eq!(quiet_filter(&format!("{kept}\n")), format!("{kept}\n"));
        }
    }

    /// P1: input from a client viewing the pane ends a wait only when it is
    /// STRICTLY newer than both the declaration and the last delivery there.
    #[test]
    fn human_input_ends_a_wait_only_after_the_declaration_and_the_last_delivery() {
        let declared = Timestamp::from_epoch(1_000);
        let delivered = Some(Timestamp::from_epoch(1_300));
        for (activity, delivery, ends) in [
            (None, None, false),
            (Some(999), None, false),
            (Some(1_000), None, false),
            (Some(1_001), None, true),
            (Some(1_200), delivered, false),
            (Some(1_300), delivered, false),
            (Some(1_301), delivered, true),
            (Some(1_001), Some(Timestamp::from_epoch(500)), true),
            (Some(u64::MAX), None, false),
        ] {
            assert_eq!(
                super::human_input_ends_wait(activity, declared, delivery),
                ends,
                "{activity:?} after {delivery:?}"
            );
        }
    }

    /// Every summary ae writes for a challenge reads back as that challenge
    /// through the ONE grammar: as written, unconfirmed, refused before its
    /// paste, and abandoned — by the real abandoned-delivery writer, under
    /// every hold it can name.
    #[test]
    fn one_grammar_reads_back_every_challenge_summary_ae_writes() {
        use super::{Challenge, challenge_named, challenge_summary};
        use crate::deliver::DeferHeld;
        let dir = std::env::temp_dir().join(format!("ae-wd-grammar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch ledger");
        let holds = [
            DeferHeld::ComposerOccupied,
            DeferHeld::ComposerUnreadable,
            DeferHeld::Viewed,
            DeferHeld::OccupiedAndViewed,
            DeferHeld::UnreadableAndViewed,
        ];
        let mut expected = Vec::new();
        for kind in [
            Challenge::Done,
            Challenge::Wait(WaitingAgent),
            Challenge::Wait(Blocked),
        ] {
            for (number, required) in [(1, 2), (2, 2), (10, 12)] {
                let written = challenge_summary(kind, number, required);
                let refused = format!("{written}{}dead pane", crate::send::REFUSED_PRE_PASTE);
                for summary in [
                    written.clone(),
                    crate::tracked::unconfirmed_summary(&written),
                    crate::tracked::unconfirmed_summary(&refused),
                ] {
                    assert_eq!(challenge_named(&summary), Some(kind), "{summary}");
                }
                for held in holds {
                    let fields = crate::tracked::EventFields {
                        ts: Timestamp::parse("2026-08-29T04:01:00Z").expect("test time"),
                        actor: "watchdog",
                        action: "wait-challenge",
                        target: "opus5:builder",
                        reference: "launch-1",
                        actor_slot: "",
                        actor_session: "aerewrite",
                        target_slot: "main",
                        target_session: "aerewrite",
                        actor_session_id: "",
                        target_session_id: "",
                        target_server: "",
                        target_pane: "",
                        target_session_uuid: "",
                        caller_server: "",
                        caller_pane: "",
                        caller_session_uuid: "",
                        identity_gap: "",
                        summary: &written,
                        body_file: "",
                    };
                    crate::tracked::record_abandoned_delivery(&dir, &fields, held, &mut Vec::new())
                        .expect("the refusal is recorded");
                    expected.push(kind);
                }
            }
        }
        let events = crate::session::SessionRead::open(&dir)
            .expect("the ledger reads")
            .events;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(events.len(), expected.len());
        for (event, kind) in events.iter().zip(expected) {
            let summary = event.summary.as_deref();
            assert_eq!(summary.and_then(challenge_named), Some(kind), "{summary:?}");
            for state in [WaitingAgent, Blocked] {
                assert_eq!(
                    super::wait_challenge_names(summary, state),
                    kind == Challenge::Wait(state)
                );
            }
        }
    }

    /// C3 (#145): only an abandoned CHALLENGE is a footprint that ends a
    /// `waiting-user`. The watchdog's other abandoned traffic — an idle nudge,
    /// a quota ask with its receipt or without — leaves it standing, and so
    /// does a challenge's words anywhere but the whole last clause.
    #[test]
    fn only_an_abandoned_challenge_ends_a_waiting_user() {
        use super::challenge_named;
        let abandoned = |reference: &str, summary: &str| {
            let reference = if reference.is_empty() {
                String::new()
            } else {
                format!(r#","ref":"{reference}""#)
            };
            after_declaration(
                "watchdog",
                crate::tracked::ABANDONED_ACTION,
                &format!(r#"{reference},"summary":"refused: busy pane; {summary}""#),
            )
        };
        // #172: the nudge that follows a wait ended on input carries this
        // clause, and it must never read back as a challenge.
        let (_, noted) = crate::watchdog_daemon::nudge_words(
            None,
            std::path::Path::new("/m"),
            None,
            "idle 5m",
            None,
            None,
            Some(crate::watchdog_daemon::WaitEnded {
                kind: QuietKind::WaitingUser,
                input_age_secs: 120,
            }),
        );
        assert_eq!(
            challenge_named(&noted),
            None,
            "the ended-wait clause is no challenge: {noted}"
        );
        for (reference, summary) in [
            ("", "idle 5m, harness waiting at input"),
            ("", noted.as_str()),
            (
                "quota-ask-0123456789abcdef",
                "quota claude · Fable — low at 85%",
            ),
            ("", "quota claude · Fable — low at 85%"),
            ("", "quota text asking confirmation 1/2 of a checkpoint"),
            ("launch-1", "waiting-user confirmation 1/2"),
            ("launch-1", "confirmation 1/2 extra"),
            ("launch-1", "blocked confirmation 1/2/3"),
            ("launch-1", "confirmation 1/x"),
            ("launch-1", "confirmation /2"),
        ] {
            let record = abandoned(reference, summary);
            assert!(stands_after("waiting-user", &record, false), "{summary}");
        }
        let lookalike = abandoned("", "idle 5m").replace("busy pane", "confirmation 1/2");
        assert!(
            stands_after("waiting-user", &lookalike, false),
            "{lookalike}"
        );
        for (reference, summary) in [
            ("launch-1", "confirmation 1/2"),
            ("", "confirmation 2/2"),
            ("", "waiting-agent confirmation 1/2"),
            ("launch-1", "blocked confirmation 1/2"),
        ] {
            let record = abandoned(reference, summary);
            assert!(!stands_after("waiting-user", &record, false), "{summary}");
        }
    }

    // ---- Quiet detection --------------------------------------------------
    //
    // PANE_SPECIMEN carries every nudge rendering the filter must strip, plus
    // the near-misses that must survive. AWK_ORACLE is the filtered result the
    // specimen is pinned against.

    const PANE_SPECIMEN: &str = r#"some ordinary prose from the agent

› ⟦ae:msg from watchdog⟧
  Status check: if you have more work, continue. Otherwise declare
  your state so I stop nudging: /Users/x/.ae/sessions/aerewrite/
  state <waiting-user|blocked|done> "<reason>"
back to real output after the block
  ❯ ⟦ae:msg from watchdog⟧
  Session goal: ship P4.1. Status check: if you have more work,
  continue. Otherwise declare your state so I stop nudging:
  /Users/x/.ae/sessions/aerewrite/state <waiting-user|blocked|done>
  "<reason>"
more real output
⟦ae:msg from watchdog⟧
Status check: if you have more work, continue. Otherwise declare your state so I stop nudging: /Users/x/.ae/sessions/aerewrite/state <waiting-user|blocked|done> "<reason>"
⟦ae:msg from watchdog⟧
a human message that is not a nudge
Session goal: ship the watchdog. Status check: if you have more work, continue. Otherwise declare your state so I stop nudging: /Users/x/.ae/sessions/aerewrite/state <waiting-user|blocked|done> "<reason>"
  └ Marked gpt56sol:reviewer done: wrapped it up
⏺ [21:28] Done — output: Marked opus5:builder waiting-user: needs review
Marked opus5:builder waiting-user: needs review
Marked opus5:builder working
I was asked: Status check: if you have more work, continue. Otherwise declare your state so I stop nudging: /x/state <waiting-user|blocked|done> "<reason>" and I replied
Marked opus5:builder sleeping
Marked two words done
the agent Marked opus5:builder done in passing
› ⟦ae:msg from watchdog⟧
  swallowed body line

  this indented line is AFTER the blank, so it survives
tail line
"#;

    const AWK_ORACLE: &str = r#"some ordinary prose from the agent

back to real output after the block
more real output
⟦ae:msg from watchdog⟧
a human message that is not a nudge
I was asked: Status check: if you have more work, continue. Otherwise declare your state so I stop nudging: /x/state <waiting-user|blocked|done> "<reason>" and I replied
Marked opus5:builder sleeping
Marked two words done
the agent Marked opus5:builder done in passing

  this indented line is AFTER the blank, so it survives
tail line
"#;

    /// The nudge exactly as the watchdog composes it, meta-dir path and
    /// all.
    const RAW_NUDGE: &str = "Status check: if you have more work, continue. \
         Otherwise declare your state so I stop nudging: \
         /Users/x/.ae/sessions/aerewrite/state \
         <waiting-user|blocked|done> \"<reason>\"";

    #[test]
    fn the_frozen_awk_is_reproduced_byte_for_byte() {
        assert_eq!(
            quiet_filter(PANE_SPECIMEN),
            AWK_ORACLE,
            "the port drifted from the awk it is a port OF"
        );
    }

    #[test]
    fn awk_record_splitting_is_reproduced_at_the_edges() {
        // `printf '%s' ""` feeds awk no records at all.
        assert_eq!(quiet_filter(""), "", "empty input is empty output");
        // A record with no terminator is still a record, and `print` terminates it.
        assert_eq!(quiet_filter("no trailing newline"), "no trailing newline\n");
        assert_eq!(quiet_filter("a\nb\n"), "a\nb\n");
        // A blank line is a record of its own and survives.
        assert_eq!(quiet_filter("\n"), "\n");
        assert_eq!(quiet_filter("a\n\nb"), "a\n\nb\n");
    }

    #[test]
    fn the_submit_header_is_the_ornament_plus_the_envelope_alone() {
        for header in [
            "› ⟦ae:msg from watchdog⟧",      // codex, captured
            "❯ ⟦ae:msg from watchdog⟧",      // claude, captured
            "  ❯  ⟦ae:msg from watchdog⟧  ", // indented, padded, trailing space
            "\t›\t⟦ae:msg from watchdog⟧",   // tabs are `[[:space:]]` too
        ] {
            assert!(submit_hdr(header), "{header:?} is a rendered nudge header");
        }
        for other in [
            "❮ ⟦ae:msg from watchdog⟧",          // a DIFFERENT arrow
            "> ⟦ae:msg from watchdog⟧",          // ascii, not an ornament
            "›⟦ae:msg from watchdog⟧",           // `[[:space:]]+` needs one
            "› ⟦ae:msg from lead⟧",              // another sender
            "› ⟦ae:msg from watchdog⟧ and more", // not alone on its line
            "⟦ae:msg from watchdog⟧",            // the bare envelope form
            "",
        ] {
            assert!(!submit_hdr(other), "{other:?} is not a rendered header");
        }
    }

    #[test]
    fn only_two_leading_whitespace_characters_are_an_indent() {
        assert!(indented("  wrapped body"));
        assert!(indented("\t\tstill indented"));
        assert!(indented(" \tmixed"));
        assert!(!indented(" one space only"));
        assert!(!indented("flush left"));
        // A BLANK line is not indented — which is what ends a rendered block.
        assert!(!indented(""));
        assert!(!indented(" "));
    }

    #[test]
    fn the_raw_nudge_matches_with_and_without_the_session_goal_prefix() {
        assert!(raw_nudge(RAW_NUDGE));
        assert!(
            raw_nudge(&format!("{RAW_NUDGE}   ")),
            "trailing space is allowed"
        );
        assert!(raw_nudge(&format!("Session goal: ship P4.1. {RAW_NUDGE}")));
        // A goal that itself contains sentence punctuation: the awk backtracks
        // over every `". "` split, so the LAST one still lands on the sentence.
        assert!(raw_nudge(&format!(
            "Session goal: land it. then rest. {RAW_NUDGE}"
        )));
        for other in [
            format!("Goal: ship. {RAW_NUDGE}"),      // not the goal prefix
            format!("I was told: {RAW_NUDGE}"),      // arbitrary prose in front
            format!("{RAW_NUDGE} and I replied"),    // the tail must END the line
            RAW_NUDGE.replace("<reason>", "reason"), // the invitation is fixed text
            "Status check: if you have more work, continue.".to_owned(),
        ] {
            assert!(!raw_nudge(&other), "{other:?} is not a raw nudge");
        }
    }

    /// A pane may still show the previous wording after the upgrade — the
    /// old sentence and invitation stay footprints, goal or no goal.
    #[test]
    fn a_previous_wording_nudge_is_still_a_footprint() {
        for text in [
            "Session goal: ship P4.1. Continue the assigned work now. Do not re-plan or ask unless blocked. Then declare state: /m/state <waiting-user|waiting-agent|blocked|done> \"<reason>\"",
            "Continue the assigned work now. Do not re-plan or ask unless blocked. Then declare state: /m/state <waiting-user|waiting-agent|blocked|done> \"<reason>\"",
        ] {
            assert!(raw_nudge(text), "the old spelling is a footprint: {text}");
            assert_eq!(quiet_filter(text), "", "the old spelling is stripped");
        }
    }

    /// A clipped goal ends in `… ` with no period, so the matcher splits
    /// there too — while a clipped lookalike with no sentence stays output.
    #[test]
    fn a_clipped_goal_nudge_is_a_footprint() {
        use crate::watchdog_daemon::nudge_text;
        let meta = std::path::Path::new("/m");
        let text = nudge_text(Some(&"g".repeat(300)), meta, None);
        assert!(text.contains('…'), "the goal is really clipped: {text}");
        assert!(raw_nudge(&text), "the clipped nudge is a footprint: {text}");
        assert_eq!(quiet_filter(&text), "", "the clipped nudge is stripped");
        let lookalike = format!("Session goal: clipped… not a sentence /x{NUDGE_TAIL}");
        assert!(!raw_nudge(&lookalike), "{lookalike:?} is not a raw nudge");
    }

    /// A blocked wait challenge's facts, for the footprint table below.
    const BLOCKED_CHECK: crate::watchdog_daemon::WaitCheck<'static> =
        crate::watchdog_daemon::WaitCheck {
            age: 300,
            confirmations: 0,
            required: 2,
            state: WaitState::Blocked,
            escalated: false,
            target: None,
        };
    /// An escalated `waiting-agent --on lead` challenge's facts.
    const ESCALATED_CHECK: crate::watchdog_daemon::WaitCheck<'static> =
        crate::watchdog_daemon::WaitCheck {
            age: 600,
            confirmations: 1,
            required: 2,
            state: WaitState::WaitingAgent,
            escalated: true,
            target: Some("lead"),
        };

    /// #174: every nudge the watchdog delivers is a footprint in its raw
    /// one-line form — all five generators, goal and no goal, with and without
    /// the #172 note, and the outstanding-own-work clause with an arbitrary
    /// reason. ONE table over the generators themselves, so a generator whose
    /// shape the matcher cannot strip fails HERE rather than as pane motion.
    #[test]
    fn every_delivered_nudge_is_a_footprint_in_its_raw_one_line_form() {
        use crate::watchdog_daemon::{
            WaitEnded, done_challenge_text, idle_nudge_text, idle_nudge_text_waiting, nudge_text,
            nudge_words, wait_challenge_text,
        };
        let meta = std::path::Path::new("/Users/x/.ae/sessions/demo");
        let ended = WaitEnded {
            kind: QuietKind::WaitingUser,
            input_age_secs: 300,
        };
        let check = |label: &str, text: &str| {
            assert!(
                raw_nudge(text),
                "{label}: the raw one-line form is a footprint: {text}"
            );
            assert_eq!(quiet_filter(text), "", "{label}: stripped from the capture");
            assert_eq!(
                quiet_hash(&format!("live output\n{text}\n")),
                quiet_hash("live output\n"),
                "{label}: the delivery must not move the pane hash"
            );
        };
        let reason = "waiting on 1 request";
        for (goal_label, goal) in [("", None), ("goal ", Some("ship P4.1"))] {
            for (label, text) in [
                ("nudge", nudge_text(goal, meta, None)),
                (
                    "nudge noted",
                    nudge_words(goal, meta, None, "idle 449m", None, None, Some(ended)).0,
                ),
                ("idle", idle_nudge_text(goal, meta, None)),
                (
                    "idle noted",
                    nudge_words(goal, meta, Some(300), "idle 5m", None, None, Some(ended)).0,
                ),
                (
                    "idle waiting",
                    idle_nudge_text_waiting(goal, meta, reason, None),
                ),
                (
                    "idle waiting noted",
                    nudge_words(
                        goal,
                        meta,
                        Some(300),
                        "idle 5m",
                        Some(reason),
                        None,
                        Some(ended),
                    )
                    .0,
                ),
                ("done", done_challenge_text(goal, meta, 300, 0, 2)),
                (
                    "wait blocked",
                    wait_challenge_text(goal, meta, &BLOCKED_CHECK),
                ),
                (
                    "wait escalated",
                    wait_challenge_text(goal, meta, &ESCALATED_CHECK),
                ),
            ] {
                check(&format!("{goal_label}{label}"), &text);
            }
        }
        // The reason is free text: sentence punctuation and the clause's own
        // words inside it must not break the match.
        for reason in [
            "waiting on 1 request",
            "waiting on 2 requests. ae still shows you things — done?",
        ] {
            for goal in [None, Some("ship P4.1")] {
                check(
                    &format!("waiting reason {reason:?}"),
                    &idle_nudge_text_waiting(goal, meta, reason, None),
                );
                check(
                    &format!("waiting reason {reason:?} noted"),
                    &nudge_words(
                        goal,
                        meta,
                        Some(300),
                        "idle 5m",
                        Some(reason),
                        None,
                        Some(ended),
                    )
                    .0,
                );
            }
        }
    }

    /// #174 invariant 4: the fixed shapes must not widen the filter. A
    /// transcript that quotes the reminder — the sentence without the
    /// invitation, or the whole shape with foreign text in front, or the
    /// waiting clause with no nudge before it — is real pane content.
    #[test]
    fn an_idle_or_waiting_lookalike_stays_output() {
        for line in [
            format!("{NUDGE_IDLE_PREFIX}{NUDGE_SENTENCE} and then I replied"),
            format!("I was asked: {NUDGE_IDLE_PREFIX}{NUDGE_SENTENCE} Next steps: /x{NUDGE_TAIL}"),
            format!("you{NUDGE_WAITING_OPEN}things{NUDGE_WAITING_CLOSE}"),
        ] {
            assert!(!raw_nudge(&line), "{line:?} is not a raw nudge");
            assert_eq!(quiet_filter(&format!("{line}\n")), format!("{line}\n"));
        }
    }

    /// #172 invariant 2: the ended-wait note rides INSIDE the nudge body —
    /// between the nudge sentence and the declaration invitation — so the live
    /// footprint filter strips a noted nudge exactly when it strips the plain
    /// one, goal or no goal. Both `note_slot` callers are covered, and BOTH are
    /// footprints in both goal forms: the note must not move either verdict.
    /// The note's own words come from the renderer, so the pin is on the bytes
    /// ae really delivers.
    #[test]
    fn a_noted_nudge_is_a_footprint_exactly_when_the_plain_one_is() {
        use crate::watchdog_daemon::{WaitEnded, idle_nudge_text, nudge_text, nudge_words};
        let meta = std::path::Path::new("/Users/x/.ae/sessions/aerewrite");
        let ended = WaitEnded {
            kind: QuietKind::WaitingUser,
            input_age_secs: 300,
        };
        for goal in [None, Some("ship P4.1")] {
            for (label, plain, noted) in [
                (
                    "status",
                    nudge_text(goal, meta, None),
                    nudge_words(goal, meta, None, "idle 449m", None, None, Some(ended)).0,
                ),
                (
                    "idle",
                    idle_nudge_text(goal, meta, None),
                    nudge_words(goal, meta, Some(300), "idle 5m", None, None, Some(ended)).0,
                ),
            ] {
                assert_ne!(plain, noted, "{label}/{goal:?}: the note is really there");
                let stripped =
                    |text: &str| quiet_filter(&format!("live output\n{text}\n")) == "live output\n";
                assert!(raw_nudge(&plain), "{label}/{goal:?}: the plain verdict");
                assert_eq!(
                    raw_nudge(&noted),
                    raw_nudge(&plain),
                    "{label}/{goal:?}: the note changes no verdict"
                );
                assert!(
                    stripped(&plain),
                    "{label}/{goal:?}: the plain nudge is stripped"
                );
                assert_eq!(
                    stripped(&noted),
                    stripped(&plain),
                    "{label}/{goal:?}: the note changes no verdict in the capture filter"
                );
            }
        }
    }

    #[test]
    fn a_quoted_nudge_survives_because_it_has_neither_ornament_nor_envelope() {
        // The property the whole filter exists to preserve: an agent quoting the
        // nudge is real pane content, and must still wake the watchdog.
        let quoted = format!("I was asked: {RAW_NUDGE} and I answered");
        assert_eq!(quiet_filter(&quoted), format!("{quoted}\n"));
        assert_ne!(
            quiet_hash(&quoted),
            quiet_hash(""),
            "a quoted nudge is content, not a footprint"
        );
    }

    #[test]
    fn the_bare_envelope_is_held_and_dropped_only_when_the_nudge_follows() {
        // The pair form (unmodeled pane): both lines go.
        let pair = format!("before\n⟦ae:msg from watchdog⟧\n{RAW_NUDGE}\nafter\n");
        assert_eq!(quiet_filter(&pair), "before\nafter\n");
        // An envelope with anything else under it is a REAL watchdog message and
        // survives, envelope included.
        let lone = "before\n⟦ae:msg from watchdog⟧\nread the handover\n";
        assert_eq!(quiet_filter(lone), lone);
        // Held at end of input: the END block flushes it.
        assert_eq!(
            quiet_filter("before\n⟦ae:msg from watchdog⟧\n"),
            "before\n⟦ae:msg from watchdog⟧\n"
        );
    }

    #[test]
    fn a_rendered_block_swallows_its_indented_body_and_stops_at_the_first_flush_line() {
        let rendered = concat!(
            "real output\n",
            "› ⟦ae:msg from watchdog⟧\n",
            "  Status check: if you have more work, continue. Otherwise declare\n",
            "  your state so I stop nudging: /x/state <waiting-user|blocked|done>\n",
            "back to real output\n",
        );
        assert_eq!(quiet_filter(rendered), "real output\nback to real output\n");
        // A blank line ends the block — the swallow is bounded by the render.
        let blanked = "› ⟦ae:msg from watchdog⟧\n  body\n\n  later indented line\n";
        assert_eq!(quiet_filter(blanked), "\n  later indented line\n");
    }

    #[test]
    fn the_three_captured_echo_forms_are_dropped() {
        for echo in [
            "  └ Marked gpt56sol:reviewer done: wrapped it up", // codex
            "└ Marked gpt56sol:reviewer working",               // codex, no detail
            "⏺ [21:28] Done — output: Marked opus5:builder waiting-user: needs review", // claude
            "Marked opus5:builder waiting-user: needs review",  // unmodeled pane
            "Marked opus5:builder waiting-agent: on colead",    // the fifth state
            "Marked opus5:builder blocked.",                    // `.` remainder
            "Marked opus5:builder done",                        // bare
        ] {
            assert!(is_echo(echo), "{echo:?} is a state echo");
            assert_eq!(quiet_filter(echo), "", "{echo:?} must not reach the hash");
        }
    }

    #[test]
    fn echo_near_misses_survive_because_deafness_is_the_worse_failure() {
        for prose in [
            "Marked opus5:builder sleeping",       // not a state word
            "Marked two words done",               // `[^ ]+` cannot cross a space
            "the agent Marked opus5:builder done", // not anchored at the start
            "Marked opus5:builder doneish",        // remainder must start `:` or `.`
            "Marked  opus5:builder done",          // the agent field must be non-empty
            "⏺ [9:28] Done — output: Marked opus5:builder done", // HH must be two digits
            "⏺ [21:28] Done - output: Marked opus5:builder done", // ascii dash, not U+2014
            "└Marked opus5:builder done",          // the glyph needs whitespace after
        ] {
            assert!(!is_echo(prose), "{prose:?} is ordinary content");
            assert_eq!(quiet_filter(prose), format!("{prose}\n"));
        }
    }

    #[test]
    fn the_hash_is_stable_over_identical_content_and_moves_on_real_output() {
        let pane = "the agent is thinking\n";
        // Deterministic across processes: FNV-1a 64 of the filtered bytes,
        // computed by an independent implementation that reproduces the
        // published vectors ("a" -> 0xaf63dc4c8601ec8c).
        assert_eq!(quiet_filter(pane), pane, "ordinary content passes whole");
        assert_eq!(quiet_hash(pane), 0xeb90_b775_4e44_7149, "deterministic");
        assert_eq!(
            quiet_hash(pane),
            quiet_hash("the agent is thinking\n"),
            "equal content, equal hash"
        );
        assert_ne!(
            quiet_hash(pane),
            quiet_hash("the agent is thinking\nand answered\n"),
            "new content must move the hash — this is the YIELD signal"
        );
    }

    #[test]
    fn the_watchdogs_own_footprints_do_not_move_the_hash() {
        // The reason the filter exists: the watchdog must not wake itself up.
        let quiet_pane = "waiting on review\nMarked opus5:builder waiting-user: review\n";
        let after_nudge = format!(
            "{quiet_pane}› ⟦ae:msg from watchdog⟧\n  Status check: if you have more\n  work, continue.\n"
        );
        assert_eq!(
            quiet_hash(quiet_pane),
            quiet_hash(&after_nudge),
            "a delivered nudge and the state echo are footprints, not news"
        );
        // A human's reply IS news.
        let after_human = format!("{after_nudge}yes, please continue\n");
        assert_ne!(quiet_hash(quiet_pane), quiet_hash(&after_human));
    }

    // -- the orchestrator overview cadence -----------------------------------

    /// A fixed clock.
    const BASE: u64 = 1_700_000_000;

    fn at(offset_secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(BASE + offset_secs)
    }

    /// Stable 300s specimens for the cadence and wedge boundary tests.
    fn knobs() -> SweepKnobs {
        SweepKnobs {
            sweep_secs: 300,
            ..SweepKnobs::default()
        }
    }

    fn seen(now_offset: u64, last_done: Option<u64>, _k: &SweepKnobs) -> SweepObservation {
        SweepObservation::new(at(now_offset), last_done.map(at))
    }

    #[test]
    fn the_overview_defaults_to_a_five_minute_minimum_spacing() {
        let k = SweepKnobs::default();
        assert_eq!(k.sweep_secs, 300, "minimum spacing");
        assert_eq!(k.retry_secs, 30, "retry floor");
        assert_eq!(k.retry_max, 6, "retry ceiling");
        assert_eq!(k.wedge_secs(), 660, "SWEEP_SECS * 2 + 60");
        assert!(k.enabled());
    }

    #[test]
    fn a_delivered_overview_without_a_done_event_eventually_wedges() {
        let k = knobs();
        let prior = SweepState::default();
        let observed = seen(661, None, &k).with_overview(false, Some(at(0)), Some(at(0)));

        let booked = sweep_step(&prior, &observed, &k).expect("enabled");

        assert_eq!(booked.verdict, SweepVerdict::MetaWedged);
        assert!(
            booked
                .effects
                .contains(&SweepEffect::Alert(SweepAlert::RaiseWedge(
                    WedgeDetail::Never { deliveries: 1 }
                )))
        );
    }

    #[test]
    fn a_done_event_after_delivery_is_fresh_even_long_after_the_grace() {
        let k = knobs();
        let prior = SweepState {
            outstanding_since: Some(at(0)),
            unacknowledged_deliveries: 1,
            ..SweepState::default()
        };

        let booked = sweep_step(&prior, &seen(5_000, Some(1), &k), &k).expect("enabled");

        assert_eq!(booked.verdict, SweepVerdict::MetaSweeping);
        assert_eq!(booked.next.unacknowledged_deliveries, 0);
    }

    #[test]
    fn the_daemons_own_timestamps_clamp_rather_than_taking_a_distance() {
        // The SPLIT, pinned.
        let k = knobs();
        let jumped = SweepState {
            // Both stamped an hour ahead of the cycle clock.
            outstanding_since: Some(at(3600)),
            last_sweep: Some(at(3600)),
            ..SweepState::default()
        };
        let acc = sweep_step(&jumped, &seen(0, None, &k), &k).expect("enabled");
        assert_eq!(
            acc.verdict,
            SweepVerdict::MetaStarting,
            "a backwards clock jump must not read as an hour of elapsed grace"
        );
        assert!(
            !acc.effects
                .iter()
                .any(|e| matches!(e, SweepEffect::Alert(_))),
            "and it must raise nothing"
        );
        assert!(
            !acc.effects.contains(&SweepEffect::FireSweepNudge),
            "nor make the cadence due"
        );
    }

    #[test]
    fn only_the_orchestrator_main_slot_gets_the_cadence() {
        // Workers and spawned agents in an orchestrator session keep the normal
        // watchdog.
        assert!(is_sweep_target(true, "main"));
        for other in [
            "worker.1",
            "worker.0",
            "spawned.3",
            "Main",
            "main.1",
            " main",
        ] {
            assert!(
                !is_sweep_target(true, other),
                "{other:?} is not the orchestrator main slot"
            );
        }
        assert!(
            !is_sweep_target(false, "main"),
            "a session that is not the orchestrator has no sweep branch"
        );
        assert!(
            !is_sweep_target(true, ""),
            "an UNSTAMPED pane has no slot and keeps the ordinary watchdog"
        );
    }

    #[test]
    fn a_zero_cadence_removes_the_branch_rather_than_emptying_it() {
        // The disabled cadence, with its own control: the SAME inputs that
        // produce a wedge alert on a live cadence produce NO BRANCH at all
        // on `0` — the caller falls through to the normal watchdog.
        let prior = SweepState {
            outstanding_since: Some(at(0)),
            unacknowledged_deliveries: 1,
            ..SweepState::default()
        };
        let off = SweepKnobs {
            sweep_secs: 0,
            ..knobs()
        };
        assert!(!off.enabled());
        assert_eq!(
            sweep_step(&prior, &seen(5000, None, &off), &off),
            None,
            "sweep_secs 0 is not a branch"
        );

        let on = knobs();
        let acc = sweep_step(&prior, &seen(5000, None, &on), &on).expect("the control runs");
        assert_eq!(acc.verdict, SweepVerdict::MetaWedged);
        assert!(
            acc.effects
                .contains(&SweepEffect::Alert(SweepAlert::RaiseWedge(
                    WedgeDetail::Never { deliveries: 1 }
                ))),
            "the control proves the disabled case was disabled, not merely quiet"
        );
    }

    #[test]
    fn the_cadence_fires_on_the_first_cycle_and_then_on_the_window_boundary() {
        let k = knobs();
        let fresh = SweepState::default();
        let first = sweep_step(&fresh, &seen(0, None, &k), &k).expect("enabled");
        assert!(
            first.effects.contains(&SweepEffect::FireSweepNudge),
            "an absent last_sweep is bash's 0 — the first cycle prompts"
        );

        let prompted = SweepState {
            last_sweep: Some(at(0)),
            ..fresh
        };
        // The boundary flips the decision: 299s holds, 300s fires.
        let held = sweep_step(&prompted, &seen(299, None, &k), &k).expect("enabled");
        assert!(!held.effects.contains(&SweepEffect::FireSweepNudge));
        let due = sweep_step(&prompted, &seen(300, None, &k), &k).expect("enabled");
        assert!(due.effects.contains(&SweepEffect::FireSweepNudge));
    }

    #[test]
    fn an_unchanged_overview_never_spends_a_seat_turn() {
        let k = knobs();
        let seen = seen(900, Some(900), &k).with_overview(false, Some(at(0)), Some(at(0)));
        let booked = sweep_step(&SweepState::default(), &seen, &k).expect("enabled");
        assert!(
            !booked.effects.contains(&SweepEffect::FireSweepNudge),
            "elapsed cadence alone is not a reason to wake the seat"
        );
    }

    #[test]
    fn a_desk_edge_rides_the_next_due_overview_and_never_fires_alone() {
        let k = knobs();
        let turns = |seen: &SweepObservation| -> Vec<SweepEffect> {
            sweep_step(&SweepState::default(), seen, &k)
                .expect("enabled")
                .effects
                .into_iter()
                .filter(|effect| matches!(effect, SweepEffect::FireSweepNudge))
                .collect()
        };
        let quiet = |now| seen(now, Some(now), &k).with_overview(false, Some(at(0)), Some(at(0)));
        let changed = |now| seen(now, Some(now), &k).with_overview(true, Some(at(0)), Some(at(0)));

        assert!(
            turns(&quiet(900).with_desk(true, None)).is_empty(),
            "a desk edge alone is no turn"
        );
        assert_eq!(
            turns(&changed(300).with_desk(true, None)),
            [SweepEffect::FireSweepNudge],
            "one overview turn carries a due desk line"
        );
        assert!(turns(&changed(299).with_desk(true, None)).is_empty());

        let after_tick = changed(400).with_desk(false, Some(at(200)));
        let booked = sweep_step(&SweepState::default(), &after_tick, &k).expect("enabled");
        assert!(
            turns(&after_tick).is_empty(),
            "a stamp of the retired standalone tick still holds the overview"
        );
        assert_eq!(
            booked.next.last_delivered,
            Some(at(0)),
            "a tick is no acknowledgement boundary"
        );
        assert_eq!(
            turns(&changed(500).with_desk(false, Some(at(200)))),
            [SweepEffect::FireSweepNudge]
        );
    }

    #[test]
    fn a_changed_needs_you_set_skips_the_spacing_but_not_the_working_hold() {
        let k = knobs();
        let fires = |seen: &SweepObservation| {
            sweep_step(&SweepState::default(), seen, &k)
                .expect("enabled")
                .effects
                .contains(&SweepEffect::FireSweepNudge)
        };
        let changed = |now| seen(now, Some(now), &k).with_overview(true, Some(at(0)), Some(at(0)));
        assert!(
            !fires(&changed(10)),
            "an ordinary change waits for the spacing"
        );
        assert!(
            fires(&changed(10).with_needs_changed(true)),
            "a NEEDS YOU change is due at once"
        );
        assert!(
            !fires(
                &changed(10)
                    .with_needs_changed(true)
                    .with_working_since(Some(at(5)))
            ),
            "declared work still holds it"
        );
        let unchanged = seen(10, Some(10), &k)
            .with_overview(false, Some(at(0)), Some(at(0)))
            .with_needs_changed(true);
        assert!(!fires(&unchanged), "no change, no turn");
    }

    #[test]
    fn a_running_turn_holds_every_overview_until_its_boundary() {
        let k = knobs();
        let fires = |seen: &SweepObservation| {
            sweep_step(&SweepState::default(), seen, &k)
                .expect("enabled")
                .effects
                .contains(&SweepEffect::FireSweepNudge)
        };
        let due = seen(900, Some(900), &k).with_overview(true, Some(at(0)), Some(at(0)));
        assert!(fires(&due));
        assert!(!fires(&due.with_turn_running(true)), "a due overview waits");
        assert!(
            !fires(&due.with_needs_changed(true).with_turn_running(true)),
            "a NEEDS YOU change waits too"
        );
        let held =
            sweep_step(&SweepState::default(), &due.with_turn_running(true), &k).expect("enabled");
        assert_eq!(
            held.next.last_sweep, None,
            "a held overview spends no spacing"
        );
    }

    #[test]
    fn a_changed_overview_waits_for_the_persisted_minimum_spacing() {
        let k = knobs();
        let too_soon = seen(299, Some(299), &k).with_overview(true, Some(at(0)), Some(at(0)));
        assert!(
            !sweep_step(&SweepState::default(), &too_soon, &k)
                .expect("enabled")
                .effects
                .contains(&SweepEffect::FireSweepNudge)
        );

        let due = seen(300, Some(300), &k).with_overview(true, Some(at(0)), Some(at(0)));
        assert!(
            sweep_step(&SweepState::default(), &due, &k)
                .expect("enabled")
                .effects
                .contains(&SweepEffect::FireSweepNudge),
            "a changed overview fires exactly at the durable boundary"
        );
    }

    #[test]
    fn a_fresh_working_declaration_holds_a_changed_overview_without_booking_it() {
        let k = knobs();
        let prior = SweepState::default();
        let observed =
            seen(OVERVIEW_HOLD_WHILE_WORKING_SECS - 1, None, &k).with_working_since(Some(at(0)));

        let booked = sweep_step(&prior, &observed, &k).expect("enabled");

        assert!(
            !booked.effects.contains(&SweepEffect::FireSweepNudge),
            "human work owns the seat during the hold"
        );
        assert_eq!(
            booked.next, prior,
            "a held overview spends no delivery, retry, or spacing state"
        );
    }

    #[test]
    fn a_stale_working_declaration_no_longer_holds_the_overview() {
        let k = knobs();
        for age in [
            OVERVIEW_HOLD_WHILE_WORKING_SECS,
            OVERVIEW_HOLD_WHILE_WORKING_SECS + 1,
        ] {
            let observed = seen(age, None, &k).with_working_since(Some(at(0)));
            let booked = sweep_step(&SweepState::default(), &observed, &k).expect("enabled");

            assert!(
                booked.effects.contains(&SweepEffect::FireSweepNudge),
                "a stuck working seat must not starve the human at age {age}"
            );
        }
    }

    #[test]
    fn done_or_idle_does_not_hold_a_changed_overview() {
        let k = knobs();
        for last_done in [Some(0), None] {
            let observed = seen(1, last_done, &k);
            let booked = sweep_step(&SweepState::default(), &observed, &k).expect("enabled");
            assert!(booked.effects.contains(&SweepEffect::FireSweepNudge));
        }
    }

    #[test]
    fn an_undelivered_prompt_retries_fast_without_consuming_the_cadence_slot() {
        // The retry is a FLOOR: due 30s after the failure, on the first
        // poll at or after that point.
        let k = knobs();
        let mut state = SweepState {
            last_sweep: Some(at(0)),
            ..SweepState::default()
        };
        let effects = record_sweep(&mut state, false, at(302), &k);
        assert!(effects.is_empty(), "a fast retry escalates nothing");
        assert_eq!(state.fails, 1);
        assert_eq!(
            state.outstanding_since, None,
            "the acknowledgement grace never starts on an attempt"
        );

        // Scheduled off the SETTLED clock (302), not the cycle clock (300).
        let early = sweep_step(&state, &seen(331, None, &k), &k).expect("enabled");
        assert!(
            !early.effects.contains(&SweepEffect::FireSweepNudge),
            "one second before the retry floor"
        );
        let ready = sweep_step(&state, &seen(332, None, &k), &k).expect("enabled");
        assert!(
            ready.effects.contains(&SweepEffect::FireSweepNudge),
            "302 + 30 = 332"
        );
    }

    /// Kills: a turn after any time for seats that only left `done`, and a hold on a changed
    /// `NEEDS YOU` set, a failed or unacknowledged overview, a fresh reply or the first overview.
    #[test]
    fn seats_that_only_left_done_make_no_overview_due_and_hold_nothing_else() {
        let k = knobs();
        let settled = SweepState {
            last_sweep: Some(at(0)),
            last_delivered: Some(at(0)),
            ..SweepState::default()
        };
        let left = |now| {
            SweepObservation::new(at(now), Some(at(5)))
                .with_overview(true, Some(at(0)), Some(at(0)))
                .with_churn_only(true)
                .with_left_done_only(true)
        };
        let fires = |state: &SweepState, seen: SweepObservation| {
            let booked = sweep_step(state, &seen, &k).expect("enabled");
            booked.effects.contains(&SweepEffect::FireSweepNudge)
        };
        for now in [300, 1_800, 90_000] {
            assert!(!fires(&settled, left(now)), "silent at {now}");
            let other = left(now).with_left_done_only(false).with_churn_only(false);
            assert!(fires(&settled, other), "another change at {now}");
        }
        assert!(fires(&settled, left(10).with_needs_changed(true)));
        assert!(fires(&settled, left(10).with_reply_due(true)));
        let failed = SweepState {
            fails: 1,
            ..settled
        };
        assert!(fires(&failed, left(300)), "a failed overview repeats");
        let unread = SweepObservation {
            last_done: None,
            ..left(300)
        };
        assert!(fires(&settled, unread), "an open overview repeats");
        let first = SweepObservation::new(at(0), None).with_left_done_only(true);
        assert!(fires(&SweepState::default(), first), "the first overview");
    }

    #[test]
    fn the_retry_interval_is_clamped_to_the_cadence() {
        // An unclamped 600s retry against a 300s cadence would push
        // last_sweep into the FUTURE and DELAY the next prompt to +600.
        let k = SweepKnobs {
            retry_secs: 600,
            ..knobs()
        };
        let mut state = SweepState::default();
        assert!(record_sweep(&mut state, false, at(0), &k).is_empty());
        assert!(
            !sweep_step(&state, &seen(299, None, &k), &k)
                .expect("enabled")
                .effects
                .contains(&SweepEffect::FireSweepNudge)
        );
        assert!(
            sweep_step(&state, &seen(300, None, &k), &k)
                .expect("enabled")
                .effects
                .contains(&SweepEffect::FireSweepNudge),
            "clamped to the cadence, not delayed to the unclamped 600"
        );
    }

    #[test]
    fn past_the_retry_maximum_the_branch_alerts_once_and_returns_to_the_cadence() {
        // The retry ceiling.
        let k = knobs();
        let mut state = SweepState::default();
        for attempt in 1..=k.retry_max {
            let effects = record_sweep(&mut state, false, at(0), &k);
            assert!(effects.is_empty(), "fast retry {attempt} escalates nothing");
            assert!(!state.unreachable_alerted);
        }
        let escalation = record_sweep(&mut state, false, at(0), &k);
        assert_eq!(
            escalation,
            vec![SweepEffect::Alert(SweepAlert::RaiseUnreachable {
                undelivered: 7
            })]
        );
        assert!(state.unreachable_alerted);
        assert_eq!(
            state.last_sweep,
            Some(at(0)),
            "back to the normal cadence — no more back-dating"
        );

        // ONE alert: the next failure escalates nothing.
        assert!(
            record_sweep(&mut state, false, at(0), &k).is_empty(),
            "the unreachable alert is raised once per run"
        );

        // Cleared on a landed delivery.
        let cleared = record_sweep(&mut state, true, at(901), &k);
        assert_eq!(
            cleared,
            vec![SweepEffect::Alert(SweepAlert::ClearUnreachable)]
        );
        assert!(!state.unreachable_alerted);
        assert_eq!(state.fails, 0);
        assert_eq!(
            state.last_sweep,
            Some(at(901)),
            "a landed prompt schedules off the successful submit clock"
        );
        assert_eq!(state.outstanding_since, Some(at(901)));
        assert_eq!(state.unacknowledged_deliveries, 1);
    }

    #[test]
    fn a_retry_maximum_of_zero_escalates_on_the_first_failure() {
        // `^(0|[1-9][0-9]*)$` accepts 0, so the branch has to survive it: no
        // fast retry at all, straight to the bounded cadence.
        let k = SweepKnobs {
            retry_max: 0,
            ..knobs()
        };
        let mut state = SweepState::default();
        assert_eq!(
            record_sweep(&mut state, false, at(0), &k),
            vec![SweepEffect::Alert(SweepAlert::RaiseUnreachable {
                undelivered: 1
            })]
        );
        assert_eq!(state.last_sweep, Some(at(0)));
    }

    #[test]
    fn the_unreachable_clear_is_withheld_while_a_wedge_alert_is_still_latched() {
        // `alert-cleared` is untyped: emitting one here would erase a live "not
        // sweeping" that could then never re-fire.
        let k = knobs();
        let mut state = SweepState {
            unreachable_alerted: true,
            wedge_alerted: true,
            ..SweepState::default()
        };
        assert!(
            record_sweep(&mut state, true, at(0), &k).is_empty(),
            "reachable again, but the wedge alert owns its own clear"
        );
        assert!(!state.unreachable_alerted);
        assert!(state.wedge_alerted);
    }

    #[test]
    fn repeated_deliveries_keep_the_oldest_unacknowledged_deadline_and_eventually_wedge() {
        let k = knobs();
        let mut state = SweepState::default();
        assert!(record_sweep(&mut state, true, at(10), &k).is_empty());
        assert_eq!(state.outstanding_since, Some(at(10)), "first delivery");
        assert_eq!(state.unacknowledged_deliveries, 1);
        assert!(record_sweep(&mut state, true, at(310), &k).is_empty());
        assert_eq!(
            state.outstanding_since,
            Some(at(10)),
            "another overview cannot reset the acknowledgement grace"
        );
        assert_eq!(state.unacknowledged_deliveries, 2);

        let booked = sweep_step(&state, &seen(671, None, &k), &k).expect("enabled");
        assert_eq!(booked.verdict, SweepVerdict::MetaWedged);
        assert!(
            booked
                .effects
                .contains(&SweepEffect::Alert(SweepAlert::RaiseWedge(
                    WedgeDetail::Never { deliveries: 2 }
                )))
        );
    }

    #[test]
    fn a_deferred_delivery_uses_submit_time_for_acknowledgement_and_spacing() {
        let k = knobs();
        let mut state = SweepState::default();

        // The cycle began at t=0, a done event landed at t=90, and the
        // delivery did not actually settle until t=100.
        assert!(record_sweep(&mut state, true, at(100), &k).is_empty());
        assert_eq!(state.last_sweep, Some(at(100)));
        assert_eq!(state.outstanding_since, Some(at(100)));

        let before_spacing = sweep_step(&state, &seen(399, Some(90), &k), &k).expect("enabled");
        assert_eq!(before_spacing.verdict, SweepVerdict::MetaStarting);
        assert!(
            !before_spacing
                .effects
                .contains(&SweepEffect::FireSweepNudge),
            "spacing is anchored at the successful submit, not cycle start"
        );
        let due = sweep_step(&state, &seen(400, Some(90), &k), &k).expect("enabled");
        assert!(due.effects.contains(&SweepEffect::FireSweepNudge));
    }

    #[test]
    fn a_restart_cannot_ack_a_deferred_second_delivery_with_an_earlier_done() {
        let k = knobs();
        let mut before_restart = SweepState::default();
        assert!(record_sweep(&mut before_restart, true, at(0), &k).is_empty());

        // A later changed overview was due at t=120. While its submit was
        // deferred, the first turn acknowledged at t=150; the second delivery
        // did not actually settle until t=200.
        assert!(record_sweep(&mut before_restart, true, at(200), &k).is_empty());
        assert_eq!(before_restart.outstanding_since, Some(at(0)));
        assert_eq!(before_restart.last_sweep, Some(at(200)));
        assert_eq!(before_restart.last_delivered, Some(at(200)));

        // Lose all in-memory accounting to model a daemon restart. The two
        // distinct durable clocks are the only delivery evidence left.
        let restarted = SweepState::default();
        let persisted = seen(201, Some(150), &k).with_overview(
            false,
            before_restart.outstanding_since,
            before_restart.last_delivered,
        );
        let booked = sweep_step(&restarted, &persisted, &k).expect("enabled");
        assert_eq!(
            booked.verdict,
            SweepVerdict::MetaStarting,
            "a done before the latest delivery cannot acknowledge it"
        );
        assert_eq!(booked.next.outstanding_since, Some(at(0)));
        assert_eq!(booked.next.unacknowledged_deliveries, 1);

        let overdue = seen(661, Some(150), &k).with_overview(
            false,
            before_restart.outstanding_since,
            before_restart.last_delivered,
        );
        assert_eq!(
            sweep_step(&booked.next, &overdue, &k)
                .expect("enabled")
                .verdict,
            SweepVerdict::MetaWedged,
            "the oldest outstanding deadline still governs the wedge"
        );
    }

    #[test]
    fn the_wedge_raises_once_past_the_grace_and_the_boundary_is_strict() {
        // The grace runs from the oldest UNACKNOWLEDGED overview; the
        // comparison is `>`, so an elapsed exactly at the window is still
        // starting up.
        let k = knobs();
        let prior = SweepState {
            outstanding_since: Some(at(0)),
            unacknowledged_deliveries: 1,
            ..SweepState::default()
        };
        let edge = sweep_step(&prior, &seen(660, None, &k), &k).expect("enabled");
        assert_eq!(edge.verdict, SweepVerdict::MetaStarting);
        assert!(
            !edge
                .effects
                .iter()
                .any(|e| matches!(e, SweepEffect::Alert(SweepAlert::RaiseWedge(_)))),
            "no liveness claim is invented inside the grace"
        );

        let over = sweep_step(&prior, &seen(661, None, &k), &k).expect("enabled");
        assert_eq!(over.verdict, SweepVerdict::MetaWedged);
        assert!(
            over.effects
                .contains(&SweepEffect::Alert(SweepAlert::RaiseWedge(
                    WedgeDetail::Never { deliveries: 1 }
                ))),
            "one second past the window flips the decision"
        );
        assert!(over.next.wedge_alerted);

        // ONE alert per wedge.
        let again = sweep_step(&over.next, &seen(1200, None, &k), &k).expect("enabled");
        assert_eq!(again.verdict, SweepVerdict::MetaWedged);
        assert!(
            !again
                .effects
                .iter()
                .any(|e| matches!(e, SweepEffect::Alert(_))),
            "the wedge alert is raised once, not once per cycle"
        );
    }

    #[test]
    fn an_old_done_and_no_done_wedge_with_different_details() {
        let k = knobs();
        let prior = SweepState {
            outstanding_since: Some(at(100)),
            unacknowledged_deliveries: 2,
            ..SweepState::default()
        };
        let stalled = sweep_step(&prior, &seen(800, Some(50), &k), &k).expect("enabled");
        assert_eq!(stalled.verdict, SweepVerdict::MetaWedged);
        assert!(
            stalled
                .effects
                .contains(&SweepEffect::Alert(SweepAlert::RaiseWedge(
                    WedgeDetail::Stalled { age_secs: 700 }
                )))
        );
        let never = sweep_step(&prior, &seen(800, None, &k), &k).expect("enabled");
        assert!(
            never
                .effects
                .contains(&SweepEffect::Alert(SweepAlert::RaiseWedge(
                    WedgeDetail::Never { deliveries: 2 }
                )))
        );
    }

    #[test]
    fn a_done_after_delivery_clears_a_latched_wedge_and_reports_sweeping() {
        let k = knobs();
        let wedged = SweepState {
            outstanding_since: Some(at(700)),
            unacknowledged_deliveries: 1,
            last_sweep: Some(at(700)),
            wedge_alerted: true,
            ..SweepState::default()
        };
        let recovered = sweep_step(&wedged, &seen(800, Some(790), &k), &k).expect("enabled");
        assert_eq!(recovered.verdict, SweepVerdict::MetaSweeping);
        assert_eq!(
            recovered.effects,
            vec![SweepEffect::Alert(SweepAlert::ClearWedge)],
            "the watchdog raised it, so the watchdog clears it"
        );
        assert!(!recovered.next.wedge_alerted);
        assert!(
            recovered.next.reconciled,
            "an in-memory clear also settles the durable reconcile"
        );

        // Idempotent: no second clear.
        let steady = sweep_step(&recovered.next, &seen(900, Some(790), &k), &k).expect("enabled");
        assert!(
            !steady
                .effects
                .iter()
                .any(|e| matches!(e, SweepEffect::Alert(_) | SweepEffect::ReconcileWedge))
        );
    }

    #[test]
    fn the_durable_reconcile_is_offered_once_per_daemon_lifetime() {
        // A watchdog restarted after alerting has lost the latch, so the first
        // acknowledged overview has to reach for the event log — once.
        let k = knobs();
        let restarted = SweepState::default();
        let first_seen = seen(1, Some(1), &k).with_overview(true, Some(at(0)), Some(at(0)));
        let first = sweep_step(&restarted, &first_seen, &k).expect("enabled");
        assert_eq!(first.verdict, SweepVerdict::MetaSweeping);
        assert!(first.effects.contains(&SweepEffect::ReconcileWedge));
        assert!(first.next.reconciled);

        let second_seen = seen(400, Some(1), &k).with_overview(true, Some(at(0)), Some(at(0)));
        let second = sweep_step(&first.next, &second_seen, &k).expect("enabled");
        assert!(
            !second.effects.contains(&SweepEffect::ReconcileWedge),
            "the log is read lazily, once"
        );
    }

    #[test]
    fn the_roster_glyphs_and_alert_texts_are_the_frozen_ones() {
        assert_eq!(SweepVerdict::MetaSweeping.glyph(), "👁");
        assert_eq!(SweepVerdict::MetaWedged.glyph(), "◌");
        assert_eq!(SweepVerdict::MetaStarting.glyph(), "·");

        let wedge = SweepAlert::RaiseWedge(WedgeDetail::Stalled { age_secs: 700 });
        assert_eq!(wedge.action(), "alert");
        assert_eq!(
            wedge.summary(),
            "meta-agent not acknowledging overviews — oldest outstanding overview \
             unacknowledged for 11m (may be stuck)"
        );
        assert_eq!(
            wedge.notify(),
            Some("(meta-agent) not acknowledging overviews — may be stuck")
        );
        for text in [
            wedge.summary(),
            SweepAlert::RaiseUnreachable { undelivered: 7 }.summary(),
        ] {
            for banned in ["throttl", "dead", "missing"] {
                assert!(
                    !text.contains(banned),
                    "{text:?} must not carry {banned:?} — it would outrank the stale alert class"
                );
            }
        }
        assert_eq!(
            SweepAlert::RaiseWedge(WedgeDetail::Never { deliveries: 3 }).summary(),
            "meta-agent not acknowledging overviews — 3 delivered, zero done events (may be \
             stuck)"
        );
        let clear = SweepAlert::ClearWedge;
        assert_eq!(clear.action(), "alert-cleared");
        assert_eq!(
            clear.summary(),
            "meta-agent acknowledging overviews again (done received)"
        );
        assert_eq!(clear.notify(), None);
        let unreachable = SweepAlert::RaiseUnreachable { undelivered: 7 };
        assert_eq!(unreachable.action(), "alert");
        assert_eq!(
            unreachable.summary(),
            "meta-agent unreachable — 7 sweep nudges undelivered (not sweeping)"
        );
        assert_eq!(
            unreachable.notify(),
            Some("(meta-agent) unreachable — sweep nudges undelivered")
        );
        let reachable = SweepAlert::ClearUnreachable;
        assert_eq!(reachable.action(), "alert-cleared");
        assert_eq!(
            reachable.summary(),
            "meta-agent reachable again (sweep nudge delivered)"
        );
        assert_eq!(reachable.notify(), None);
    }

    #[test]
    fn only_a_done_at_or_after_delivery_is_reported_as_sweeping() {
        let k = knobs();
        let prior = SweepState {
            outstanding_since: Some(at(1000)),
            unacknowledged_deliveries: 1,
            ..SweepState::default()
        };
        let cases: [(Option<u64>, u64, SweepVerdict); 5] = [
            (None, 1100, SweepVerdict::MetaStarting),
            (None, 1660, SweepVerdict::MetaStarting),
            (None, 1661, SweepVerdict::MetaWedged),
            (Some(999), 2000, SweepVerdict::MetaWedged),
            (Some(1000), 5000, SweepVerdict::MetaSweeping),
        ];
        for (done, now, want) in cases {
            let acc = sweep_step(&prior, &seen(now, done, &k), &k).expect("enabled");
            assert_eq!(acc.verdict, want, "done={done:?} now={now}");
        }
    }

    /// The frozen agy frames, read from the repository so a pin cannot drift
    /// from the UI it claims to describe.
    #[expect(
        clippy::disallowed_methods,
        reason = "a fixture read in TEST code; the capability boundary in \
                  tests/it/phase3.rs inventories PRODUCT lines only"
    )]
    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("tests/fixtures/agy-composer/{name}.txt"))
            .unwrap_or_else(|why| panic!("the {name} fixture should be readable: {why}"))
    }

    /// The modal rows, as the frozen frame draws them TOP TO BOTTOM: question,
    /// then the options, then the key hint.
    const MODAL: &[&str] = &[
        "Do you trust the contents of this project?",
        "",
        "Antigravity CLI requires permission to read, edit, and execute files here.",
        "",
        "> Yes, I trust this folder",
        "  No, exit",
        "",
        "  ↑/↓ Navigate · enter Confirm",
        "Gemini 3.8 Flash · high",
    ];

    /// agy's window, read from its own adapter row.
    const HUMAN_PROMPT_WINDOW: usize = match crate::tool::ToolKind::Agy.adapter().prompt {
        Some(spec) => spec.window,
        None => 0,
    };

    /// The detector as the watchdog calls it.
    fn classify(buf: &str, agent_bin: &str) -> Option<super::HumanPrompt> {
        super::human_prompt_class(buf, agent_bin)
    }

    fn buffer(rows: &[&str]) -> String {
        rows.join("\n")
    }

    /// The REAL frame, and the text the seat's human needs. Notify says what to
    /// press, so the returned rows are the product, not a side effect.
    #[test]
    fn the_real_agy_trust_modal_is_named_with_the_question_and_the_keys_to_press() {
        let found = classify(&fixture("agy-trust-modal-frame"), "agy");
        let found = found.expect("the frozen trust modal should classify");
        assert_eq!(found.question, "Do you trust the contents of this project?");
        assert_eq!(found.keys, "↑/↓ Navigate · enter Confirm");
    }

    #[test]
    fn agy_167_only_the_measured_lowercase_hint_can_prove_the_folder() {
        let frame = fixture("agy-trust-lowercase-120x40");
        let found = classify(&frame, "agy").expect("agy 1.6.7 trust prompt");
        assert_eq!(found.keys, "↑/↓ navigate · enter confirm");
        let trust = found.trust.expect("whole measured block");
        assert_eq!(trust.folder, "/tmp/agy-trust-probe");
        assert_eq!(trust.toward_yes, None);
        for changed in ["enter Confirm", "enter accept", "enter confirm · a always"] {
            let other = frame.replace("enter confirm", changed);
            assert_ne!(other, frame);
            assert!(classify(&other, "agy").and_then(|p| p.trust).is_none());
        }
    }

    /// EVERY other frozen agy frame, including the two DRAFT frames where a
    /// human has already typed. A composer is not a prompt ae may not answer.
    #[test]
    fn no_composed_or_booting_agy_frame_is_ever_read_as_a_human_only_prompt() {
        for name in [
            "agy-composed-frame",
            "agy-composed-frame-80x24",
            "agy-draft-frame-80x24",
            "agy-wrapped-draft-frame-80x24",
            "agy-boot-frame",
        ] {
            assert_eq!(
                classify(&fixture(name), "agy"),
                None,
                "{name} must never read as a human-only prompt"
            );
        }
    }

    /// The TOOL GATE, on the byte-identical buffer: only the binary differs.
    #[test]
    fn the_same_modal_under_another_binary_is_not_a_human_only_prompt() {
        let modal = fixture("agy-trust-modal-frame");
        assert!(classify(&modal, "agy").is_some(), "agy does");
        for other in ["claude", "codex", "gemini", "opencode", "grok", ""] {
            assert_eq!(
                classify(&modal, other),
                None,
                "{other} must not classify the identical buffer"
            );
        }
    }

    /// The ANCHOR, and why it is the load-bearing half. The whole shape sits in
    /// SCROLLBACK — a transcript that DISCUSSES the modal — with ordinary rows
    /// trailing it. Without the window this classifies, so the pin is what
    /// makes dropping the anchor fail.
    #[test]
    fn the_whole_shape_in_scrollback_under_ordinary_rows_is_not_a_prompt() {
        let mut rows: Vec<&str> = MODAL.to_vec();
        rows.extend(vec![
            "and then the agent explained what the modal had said";
            HUMAN_PROMPT_WINDOW
        ]);
        assert_eq!(classify(&buffer(&rows), "agy"), None);
        // Same rows, same order — only the DISTANCE from the bottom differs.
        assert!(classify(&buffer(MODAL), "agy").is_some());
    }

    /// The window's exact edge, in both directions, so its value is a fact and
    /// not a spare margin.
    #[test]
    fn a_modal_at_the_window_edge_latches_and_one_row_past_it_does_not() {
        let pad = |extra: usize| {
            let mut rows: Vec<&str> = MODAL.to_vec();
            while rows.len() < HUMAN_PROMPT_WINDOW + extra {
                rows.push("status row");
            }
            buffer(&rows)
        };
        assert!(
            classify(&pad(0), "agy").is_some(),
            "a question on the window's first row still counts"
        );
        assert_eq!(
            classify(&pad(1), "agy"),
            None,
            "one row further up it is out of the window"
        );
    }

    /// The FENCE guard, scoped to the window. The modal shape is drawn INSIDE a
    /// composer here, which no frozen frame does — so this is the pin that
    /// makes removing the composer check fail rather than pass by luck.
    #[test]
    fn the_modal_shape_drawn_inside_a_live_composer_is_not_a_human_only_prompt() {
        let fence = "─".repeat(80);
        let rows = vec![
            "Do you trust the contents of this project?",
            "> Yes, I trust this folder",
            "  No, exit",
            "  ↑/↓ Navigate · enter Confirm",
            &fence,
            ">",
            &fence,
            "? for shortcuts                       Gemini 3.8 Flash · high",
        ];
        assert_eq!(classify(&buffer(&rows), "agy"), None);
    }

    /// The SHAPE, one part removed at a time: each is required, none is
    /// decorative.
    #[test]
    fn a_prompt_missing_any_one_of_its_parts_is_not_classified() {
        let without = |drop: &str| {
            let rows: Vec<&str> = MODAL.iter().copied().filter(|row| *row != drop).collect();
            classify(&buffer(&rows), "agy")
        };
        assert_eq!(without("Do you trust the contents of this project?"), None);
        assert_eq!(without("  ↑/↓ Navigate · enter Confirm"), None);
        assert_eq!(without("> Yes, I trust this folder"), None, "none selected");
        // The SELECTED row is the load-bearing discriminator; a sibling that is
        // really prose still counts, which errs toward naming a seat rather
        // than leaving a human waiting on one nobody mentions.
        assert!(
            without("  No, exit").is_some(),
            "the description is a sibling"
        );
    }

    /// ONE option is not a choice. Every MODAL fixture carries a description
    /// row that counts as a sibling, so without this the sibling check could be
    /// deleted and every other pin would stay green — the check is the only
    /// thing standing between a question-plus-one-line and a named seat.
    #[test]
    fn a_question_with_a_single_option_row_and_no_sibling_is_not_a_prompt() {
        let rows = [
            "Do you trust the contents of this project?",
            "> Yes, I trust this folder",
            "  ↑/↓ Navigate · enter Confirm",
            "Gemini 3.8 Flash · high",
        ];
        assert_eq!(classify(&buffer(&rows), "agy"), None);
        // The SAME frame with one sibling restored is a choice, so the pin is
        // about the sibling and not about the rest of the shape.
        let with_sibling = [
            "Do you trust the contents of this project?",
            "> Yes, I trust this folder",
            "  No, exit",
            "  ↑/↓ Navigate · enter Confirm",
            "Gemini 3.8 Flash · high",
        ];
        assert!(classify(&buffer(&with_sibling), "agy").is_some());
    }

    /// The selection TRAVELS: a human pressing ↓ puts `>` on the last option,
    /// where there is no row beneath it. Reading the sibling on one side only
    /// would lose the modal exactly when someone is working through it.
    #[test]
    fn a_modal_whose_selection_sits_on_its_last_option_is_still_a_prompt() {
        let moved: Vec<&str> = MODAL
            .iter()
            .map(|row| match *row {
                "> Yes, I trust this folder" => "  Yes, I trust this folder",
                "  No, exit" => "> No, exit",
                other => other,
            })
            .collect();
        let found = classify(&buffer(&moved), "agy");
        assert!(found.is_some(), "selection on the last option still counts");
        assert_eq!(
            found.map(|prompt| prompt.keys).unwrap_or_default(),
            "↑/↓ Navigate · enter Confirm"
        );
    }

    /// The PAIRING, over a window that carries its own `?` row above the modal.
    /// A single-shot first match pairs that row with the real hint, finds no
    /// selected option between them, and reports nothing — losing a live modal
    /// because of text that merely sits above it.
    #[test]
    fn a_question_row_above_the_modal_does_not_hide_the_modal_below_it() {
        // The leaked hint literal is what makes this bite: the chatter question
        // pairs with IT, encloses no selected row, and a single-shot match
        // stops there — with the real modal sitting right underneath.
        let mut rows = vec![
            "so I asked it, do you want me to continue?",
            "it said to press ↑/↓ Navigate · enter Confirm at the modal",
        ];
        rows.extend_from_slice(MODAL);
        let found = classify(&buffer(&rows), "agy");
        let found = found.expect("the modal below the chatter still classifies");
        assert_eq!(found.keys, "↑/↓ Navigate · enter Confirm");
    }

    /// A claude frame from the repository: the measured trust modal, or a
    /// harness frame whose composer is drawn.
    #[expect(
        clippy::disallowed_methods,
        reason = "a fixture read in TEST code; the capability boundary in \
                  tests/it/phase3.rs inventories PRODUCT lines only"
    )]
    fn claude_frame(path: &str) -> String {
        std::fs::read_to_string(format!("tests/fixtures/{path}"))
            .unwrap_or_else(|why| panic!("the {path} fixture should be readable: {why}"))
    }

    /// The detector as the watchdog calls it for a claude seat.
    fn claude(buf: &str) -> Option<super::HumanPrompt> {
        super::human_prompt_class(buf, "claude")
    }

    #[test]
    fn claude_first_start_needs_a_theme_choice_and_never_accepts_a_key_from_ae() {
        // First start, rows 20 to 38. Only the horizontal rules are shortened.
        let screen = r#" Choose the text style that looks best with your terminal
 To change this later, run /theme

 ❯ ✔ Auto (match terminal)
     Dark mode
     Light mode
     Dark mode (colorblind-friendly)
     Light mode (colorblind-friendly)
     Dark mode (ANSI colors only)
     Light mode (ANSI colors only)

 ╌╌╌
  1  function greet() {
  2 -  console.log("Hello, World!");
  2 +  console.log("Hello, Claude!");
  3  }
 ╌╌╌

 ↑/↓ to navigate · enter to continue · ctrl+t to disable highlighting"#;
        let prompt = claude(screen).expect("the theme picker");
        assert!(prompt.question.contains("text style"));
        assert!(!prompt.dismiss && prompt.trust.is_none());
        assert!(claude(&screen.replacen('\n', "\n\n", 1)).is_none());
        assert!(claude(&format!("{screen}\nReady")).is_none());
        assert!(claude(&screen.replace("/theme", "/other")).is_none());
        assert!(claude(&screen.replace("Choose", "Quote")).is_none());
        assert!(codex(screen).is_none());
    }

    /// claude's window, read from its own adapter row.
    const CLAUDE_WINDOW: usize = match crate::tool::ToolKind::Claude.adapter().prompt {
        Some(spec) => spec.window,
        None => 0,
    };

    const TRUST2354: &str =
        include_str!("../../tests/fixtures/claude-trust/claude-trust-modal-2.1.354-120x40.txt");

    #[test]
    fn trust2354_the_whole_measured_prompt_names_its_folder_and_yes_selection() {
        let yes = TRUST2354
            .replace("❯ No, exit", "  No, exit")
            .replace("  Yes, I trust this folder", "❯ Yes, I trust this folder");
        assert_ne!(yes, TRUST2354);
        for (frame, arrow) in [
            (TRUST2354, Some(crate::tmux::Key::Down)),
            (yes.as_str(), None),
        ] {
            let found = claude(frame).expect("the measured prompt is named");
            assert_eq!(found.kind, super::DialogKind::FolderTrust);
            assert_eq!(found.question, "Trust this folder?");
            assert_eq!(found.keys, "enter to confirm · esc to cancel");
            assert!(!found.dismiss);
            assert!(found.differs.is_none());
            let trust = found.trust.expect("the measured block is whole");
            assert_eq!(trust.folder, "/private/tmp/scratch-dialog-0000/work");
            assert_eq!(trust.toward_yes, arrow);
            assert!(trust.wrapped.is_none());
            assert!(!trust.folderless());
            let input = crate::tool::ToolKind::Claude.adapter().input;
            assert!(!super::has_composer(
                &frame.lines().collect::<Vec<_>>(),
                input
            ));
        }
        for other in ["agy", "codex", "muse", "claude-2", ""] {
            assert!(
                super::human_prompt_class(TRUST2354, other)
                    .and_then(|prompt| prompt.trust)
                    .is_none(),
                "{other}: a foreign binary cannot authorize trust"
            );
        }
    }

    #[test]
    fn trust2354_only_the_whole_measured_block_authorizes_trust() {
        let rule = TRUST2354
            .lines()
            .find(|row| !row.trim().is_empty())
            .expect("measured rule");
        let mixed = rule.replacen('─', "▔", 1);
        for (from, to) in [
            (rule, "─"),
            (rule, ""),
            (rule, mixed.as_str()),
            ("Trust this folder?", "Trust this account?"),
            ("/private/tmp/scratch-dialog-0000/work", "relative/work"),
            ("/private/tmp/scratch-dialog-0000/work", "/tmp/a\n /tmp/b"),
            (
                "Files here can run code without asking. Learn more",
                "Learn more",
            ),
            ("Learn more", "Learn more\n\n Run all scripts?"),
            ("❯ No, exit", "  No, exit"),
            ("  Yes, I trust this folder", "❯ Yes, I trust this folder"),
            ("❯ No, exit", "❯ 1. No, exit"),
            (
                "  Yes, I trust this folder",
                "  Yes, I trust this folder forever",
            ),
            (
                "  Yes, I trust this folder",
                "  Always trust\n   Yes, I trust this folder",
            ),
            (
                "❯ No, exit\n   Yes, I trust this folder",
                "❯ Yes, I trust this folder\n   No, exit",
            ),
            ("esc to cancel", "esc to cancel · a always"),
            ("esc to cancel", "esc to cancel\n⏺ another row"),
        ] {
            let drifted = TRUST2354.replacen(from, to, 1);
            assert_ne!(drifted, TRUST2354, "fixture edit must apply: {from}");
            assert!(
                claude(&drifted).and_then(|prompt| prompt.trust).is_none(),
                "unmeasured block: {from:?} -> {to:?}"
            );
        }
        let changed_body = TRUST2354.replace(
            "Files here can run code without asking. Learn more",
            "Unmeasured warning",
        );
        let named = claude(&changed_body).expect("the known prompt shape still names the question");
        assert_eq!(named.question, "Trust this folder?");
        assert!(named.trust.is_none());
        assert!(!named.dismiss);
        let idle = include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        let history = format!("{}\n{idle}", TRUST2354.trim_end());
        assert!(claude(&history).and_then(|prompt| prompt.trust).is_none());
        let quote = TRUST2354
            .trim_end()
            .lines()
            .map(|row| format!("⏺ {row}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(claude(&quote).and_then(|prompt| prompt.trust).is_none());
    }

    #[test]
    fn trust_after_a_crash_can_replace_the_old_composers_lower_rule() {
        let rule = "─".repeat(120);
        let frame = format!("{rule}\n❯ Killed: 9\n\n{}", TRUST2354.trim_start());
        assert!(claude(&frame).and_then(|prompt| prompt.trust).is_some());
    }

    #[test]
    fn trust2354_a_named_fragment_cannot_hide_a_whole_measured_prompt_below_it() {
        let old = include_str!("../../tests/fixtures/claude-trust/claude-trust-modal-200x50.txt");
        let old_rows: Vec<&str> = old
            .lines()
            .skip_while(|row| !row.starts_with('─'))
            .collect();
        let old_fragment = old_rows[..6].join("\n");
        assert!(old_fragment.contains("Accessing workspace:"));
        assert!(old_fragment.contains("Quick safety check:"));
        assert!(!old_fragment.contains("to confirm"));
        for prefix in ["Trust this folder?", old_fragment.as_str()] {
            let frame = format!("{prefix}\n{TRUST2354}");
            let prompt = claude(&frame).expect("the live prompt is named");
            assert_eq!(prompt.question, "Trust this folder?", "{prefix}");
            let trust = prompt
                .trust
                .expect("the live block below the fragment is whole");
            assert_eq!(trust.folder, "/private/tmp/scratch-dialog-0000/work");
            assert_eq!(trust.toward_yes, Some(crate::tmux::Key::Down));
        }
        // Trying the new layout first cannot hide a live old one either.
        let frame = format!("Trust this folder?\n{}", old_rows.join("\n"));
        let old_whole = claude(old).expect("the older measured prompt");
        let found = claude(&frame).expect("the live older prompt is named");
        assert_eq!(found.question, old_whole.question);
        assert_eq!(found.trust, old_whole.trust);
        assert!(found.trust.is_some());
    }

    /// The 2.1.354 folder row stands alone: a paragraph drawn right under it,
    /// with no blank row between, could be a wrapped folder's second row, so
    /// the block is named and never answered.
    #[test]
    fn the_2354_folder_row_needs_a_blank_row_under_it() {
        let folder = "/private/tmp/scratch-dialog-0000/work";
        let joined = TRUST2354.replacen(&format!("{folder}\n\n"), &format!("{folder}\n"), 1);
        assert_ne!(joined, TRUST2354);
        let named = claude(&joined).expect("the prompt shape is still named");
        assert_eq!(named.question, "Trust this folder?");
        assert!(named.trust.is_none());
        assert!(claude(TRUST2354).and_then(|found| found.trust).is_some());
    }

    /// The REAL claude frames at both measured sizes. The question row runs on
    /// into the next sentence wherever the width wraps it, so what is reported
    /// is the question through its `?`, the same at every width.
    #[test]
    fn the_real_claude_trust_modal_is_named_at_both_measured_sizes() {
        for name in ["80x24", "200x50"] {
            let frame = claude_frame(&format!("claude-trust/claude-trust-modal-{name}.txt"));
            let found = claude(&frame).unwrap_or_else(|| panic!("{name} should classify"));
            assert_eq!(
                found.question,
                "Quick safety check: Is this a project you created or one you trust?",
                "{name}"
            );
            assert_eq!(found.keys, "Enter to confirm · Esc to cancel", "{name}");
        }
    }

    /// The TOOL GATE both ways: claude's modal under any other binary, and
    /// agy's modal under claude, are not prompts.
    #[test]
    fn the_claude_modal_is_named_only_for_the_claude_binary() {
        let modal = claude_frame("claude-trust/claude-trust-modal-80x24.txt");
        assert!(claude(&modal).is_some(), "claude does");
        for other in [
            "agy", "codex", "gemini", "opencode", "grok", "muse", "claude-2", "",
        ] {
            assert_eq!(
                super::human_prompt_class(&modal, other),
                None,
                "{other} must not classify the identical buffer"
            );
        }
        assert_eq!(claude(&fixture("agy-trust-modal-frame")), None);
    }

    /// The trust block read WHOLE from the measured frames: the folder as drawn
    /// and the arrow onto trust-yes (claude preselects No, agy Yes).
    #[test]
    fn the_measured_trust_blocks_name_their_folder_and_the_arrow_onto_yes() {
        use crate::tmux::Key::{Down, Up};
        let sighting = |frame: &str, bin: &str| super::human_prompt_class(frame, bin)?.trust;
        let seen = |folder: &str, toward_yes| {
            Some(super::TrustSighting {
                folder: folder.to_owned(),
                wrapped: None,
                toward_yes,
                variant: super::TrustVariant::Plain,
                block: String::new(),
            })
        };
        for size in ["80x24", "200x50"] {
            let frame = claude_frame(&format!("claude-trust/claude-trust-modal-{size}.txt"));
            let folder = "/tmp/claude-trust-probe";
            assert_eq!(
                sighting(&frame, "claude"),
                seen(folder, Some(Down)),
                "{size}"
            );
            let yes = frame
                .replace("❯ No, exit", "  No, exit")
                .replace("  Yes, I trust", "❯ Yes, I trust");
            assert_eq!(sighting(&yes, "claude"), seen(folder, None), "{size}");
        }
        let agy = fixture("agy-trust-modal-frame");
        assert_eq!(sighting(&agy, "agy"), seen("/tmp/agy-trust-probe", None));
        let no = agy
            .replace("> Yes", "  Yes")
            .replace("  No, exit", "> No, exit");
        assert_eq!(sighting(&no, "agy"), seen("/tmp/agy-trust-probe", Some(Up)));
        // The frame's model label under the hint is agy's ONE trailer row.
        assert!(
            agy.contains("Gemini 3.8 Flash · high"),
            "trailer load-bearing"
        );
    }

    /// Anything but the measured block WHOLE is still a prompt to NAME, and
    /// never one to answer.
    #[test]
    fn a_prompt_that_is_not_the_whole_measured_trust_block_is_named_but_not_trust() {
        let agy = fixture("agy-trust-modal-frame");
        let claude = claude_frame("claude-trust/claude-trust-modal-80x24.txt");
        let hint = "  ↑/↓ Navigate · enter Confirm";
        for (bin, frame, from, to) in [
            ("agy", &agy, "> Yes", "  Allow all commands\n> Yes"),
            (
                "agy",
                &agy,
                "> Yes, I trust this folder\n  No, exit",
                "  No, exit\n> Yes, I trust this folder",
            ),
            ("agy", &agy, "  No, exit", "> No, exit"),
            ("agy", &agy, "/tmp/agy-trust-probe", "~"),
            ("agy", &agy, "/tmp/agy-trust-probe", "/tmp/a\n/tmp/b"),
            ("agy", &agy, "Accessing workspace:", "Tool output:"),
            ("agy", &agy, "read, edit, and execute", "execute"),
            (
                "agy",
                &agy,
                hint,
                "  ↑/↓ Navigate · enter Confirm · a always",
            ),
            (
                "agy",
                &agy,
                hint,
                "  ↑/↓ Navigate · enter Confirm\nstatus\nmore",
            ),
            (
                "claude",
                &claude,
                "Security guide",
                "Security guide\n\nAnything else",
            ),
            ("claude", &claude, "If not,", "If so,"),
            ("claude", &claude, "Esc to cancel", "Esc to cancel\nbelow"),
        ] {
            let drifted = frame.replacen(from, to, 1);
            let found = super::human_prompt_class(&drifted, bin)
                .unwrap_or_else(|| panic!("{bin}: {to:?} is still named"));
            assert_eq!(found.trust, None, "{bin}: {from:?} -> {to:?}");
        }
    }

    /// claude 2.1.322 draws the block the 2.1.281 spec measured, at both
    /// sizes: the version drift did not move the detector.
    #[test]
    fn the_claude_2_1_322_trust_modal_still_reads_whole() {
        for size in ["80x24", "200x50"] {
            let frame = claude_frame(&format!(
                "claude-trust/claude-trust-modal-2.1.322-{size}.txt"
            ));
            let found = claude(&frame).unwrap_or_else(|| panic!("{size} should classify"));
            assert_eq!(found.keys, "Enter to confirm · Esc to cancel", "{size}");
            assert_eq!(
                found.trust,
                Some(super::TrustSighting {
                    folder: "/tmp/claude-trust-probe".to_owned(),
                    wrapped: None,
                    toward_yes: Some(crate::tmux::Key::Down),
                    variant: super::TrustVariant::Plain,
                    block: String::new(),
                }),
                "{size}"
            );
        }
    }

    /// The detector as the watchdog calls it for a codex seat.
    fn codex(buf: &str) -> Option<super::HumanPrompt> {
        super::human_prompt_class(buf, "codex")
    }

    /// The codex 0.167.0 folder-trust frames, measured whole.
    const CODEX_TRUST: [&str; 3] = ["80x24", "200x50", "39x23"];

    fn codex_trust(size: &str) -> String {
        claude_frame(&format!("codex-trust/codex-trust-modal-{size}.txt"))
    }

    /// The REAL codex frames at every measured size: named by their question
    /// and hint, and read whole with trust-yes already selected, so the answer
    /// is the Enter alone.
    #[test]
    fn the_real_codex_trust_modal_is_named_and_read_whole_at_every_measured_size() {
        for size in CODEX_TRUST {
            let found =
                codex(&codex_trust(size)).unwrap_or_else(|| panic!("{size} should classify"));
            assert_eq!(found.question, "Trust this folder?", "{size}");
            assert_eq!(found.keys, "enter continue · esc back", "{size}");
            assert!(!found.dismiss, "{size}");
            assert_eq!(
                found.trust,
                Some(super::TrustSighting {
                    folder: "/tmp/codex-trust-probe".to_owned(),
                    wrapped: None,
                    toward_yes: None,
                    variant: super::TrustVariant::Plain,
                    block: String::new(),
                }),
                "{size}"
            );
        }
        // The selection moved onto "Back" by the human: the arrow back is Up.
        let back = codex_trust("80x24")
            .replace("› 1. Trust and continue", "  1. Trust and continue")
            .replace("  2. Back to", "› 2. Back to");
        assert_eq!(
            codex(&back).and_then(|found| found.trust),
            Some(super::TrustSighting {
                folder: "/tmp/codex-trust-probe".to_owned(),
                wrapped: None,
                toward_yes: Some(crate::tmux::Key::Up),
                variant: super::TrustVariant::Plain,
                block: String::new(),
            })
        );
    }

    /// The codex 0.180.0 frames: the 0.167.0 block with one more key in its hint.
    const CODEX_TRUST_180: [&str; 3] = ["0.180.0-80x24", "0.180.0-200x50", "0.180.0-39x23"];
    const CODEX_HINT: &str = "enter continue · esc back";
    const CODEX_HINT_180: &str = "enter continue · esc back · ⌃c quit";

    #[test]
    fn codextrust180_the_three_key_hint_reads_whole_at_every_measured_size() {
        for size in CODEX_TRUST_180 {
            let frame = codex_trust(size);
            assert_eq!(
                frame.trim_end().lines().last().map(str::trim),
                Some(CODEX_HINT_180),
                "{size}: the measured last row"
            );
            let found = codex(&frame).unwrap_or_else(|| panic!("{size} should classify"));
            assert_eq!(found.kind, super::DialogKind::FolderTrust, "{size}");
            assert_eq!(found.question, "Trust this folder?", "{size}");
            assert_eq!(found.keys, CODEX_HINT_180, "{size}: the row that is drawn");
            assert!(!found.dismiss, "{size}");
            assert_eq!(found.differs, None, "{size}");
            assert_eq!(
                found.trust,
                Some(super::TrustSighting {
                    folder: "/tmp/codex-trust-probe".to_owned(),
                    wrapped: None,
                    toward_yes: None,
                    variant: super::TrustVariant::Plain,
                    block: String::new(),
                }),
                "{size}"
            );
        }
        // The selection moved onto "Back" by the human: the arrow back is Up.
        let back = codex_trust(CODEX_TRUST_180[0])
            .replace("› 1. Trust and continue", "  1. Trust and continue")
            .replace("  2. Back to", "› 2. Back to");
        assert_eq!(
            codex(&back)
                .and_then(|found| found.trust)
                .and_then(|trust| trust.toward_yes),
            Some(crate::tmux::Key::Up)
        );
    }

    /// Two whole rows are measured. A part of one, a longer one at either end or
    /// another order is no measured hint: it is named, never answered.
    #[test]
    fn codextrust180_any_other_hint_row_is_named_but_not_trust() {
        for (size, drawn) in [("80x24", CODEX_HINT), (CODEX_TRUST_180[0], CODEX_HINT_180)] {
            let frame = codex_trust(size);
            for other in [
                "enter continue",
                "enter continue · esc",
                "enter continue · esc back ·",
                "enter continue · esc back · ⌃c",
                "enter continue · esc back · ⌃c quit now",
                "enter continue · esc back · ⌃c quit · a always",
                "enter continue · esc back · ^c quit",
                "enter continue · esc back · ⌃d quit",
                "enter continue · ⌃c quit",
                "enter continue · ⌃c quit · esc back",
                "press enter continue · esc back",
                "press enter continue · esc back · ⌃c quit",
            ] {
                let drifted = frame.replacen(drawn, other, 1);
                assert_ne!(drifted, frame, "{size}: the hint must occur");
                let found =
                    codex(&drifted).unwrap_or_else(|| panic!("{size}: {other:?} is still named"));
                assert_eq!(found.trust, None, "{size}: {other:?}");
            }
        }
    }

    /// Only the last row can be the hint. With both measured rows drawn, the
    /// first is not the last: nothing is named, so nothing is answered.
    #[test]
    fn codextrust180_two_hint_rows_are_no_prompt() {
        for (size, drawn) in [("80x24", CODEX_HINT), (CODEX_TRUST_180[0], CODEX_HINT_180)] {
            let frame = codex_trust(size);
            for both in [
                "enter continue · esc back\n  enter continue · esc back · ⌃c quit",
                "enter continue · esc back · ⌃c quit\n  enter continue · esc back",
            ] {
                let drifted = frame.replacen(drawn, both, 1);
                assert_ne!(drifted, frame, "{size}: the hint must occur");
                assert_eq!(codex(&drifted), None, "{size}: {both:?}");
            }
        }
    }

    /// The new hint loosens nothing else of the block.
    #[test]
    fn codextrust180_the_rest_of_the_block_stays_exact() {
        let frame = codex_trust(CODEX_TRUST_180[0]);
        for (from, to) in [
            (
                "  2. Back to Agent Command Center",
                "  2. Back to Agent Command Center\n  3. Always trust",
            ),
            (
                "› 1. Trust and continue\n  2. Back to Agent Command Center",
                "  2. Back to Agent Command Center\n› 1. Trust and continue",
            ),
            ("› 1. Trust and continue", "› 1. Trust"),
            ("  /tmp/codex-trust-probe", "  ~/elsewhere"),
            ("  /tmp/codex-trust-probe", "  /tmp/codex-\n  trust-probe"),
            ("  Folder access", "  Tool output"),
            ("will be saved.", "will be kept."),
        ] {
            let drifted = frame.replacen(from, to, 1);
            assert_ne!(drifted, frame, "{from:?} must occur");
            let found = codex(&drifted).unwrap_or_else(|| panic!("{to:?} is still named"));
            assert_eq!(found.trust, None, "{from:?} -> {to:?}");
        }
        for other in ["claude", "agy", "gemini", "opencode", "grok", "muse", ""] {
            assert_eq!(super::human_prompt_class(&frame, other), None, "{other}");
        }
    }

    /// The TOOL GATE both ways for the codex block.
    #[test]
    fn the_codex_trust_modal_is_named_only_for_the_codex_binary() {
        let modal = codex_trust("80x24");
        for other in [
            "claude", "agy", "gemini", "opencode", "grok", "muse", "codex-2", "",
        ] {
            assert_eq!(super::human_prompt_class(&modal, other), None, "{other}");
        }
        let claude = claude_frame("claude-trust/claude-trust-modal-80x24.txt");
        assert_eq!(codex(&claude), None);
    }

    /// Anything but the measured codex block WHOLE is still named, never trust.
    #[test]
    fn a_codex_prompt_that_is_not_the_whole_measured_trust_block_is_named_but_not_trust() {
        let frame = codex_trust("80x24");
        for (from, to) in [
            (
                "  2. Back to Agent Command Center",
                "  2. Back to Agent Command\n     Center",
            ),
            (
                "  2. Back to Agent Command Center",
                "  2. Back to Agent Command Center\n  3. Always trust",
            ),
            (
                "› 1. Trust and continue\n  2. Back to Agent Command Center",
                "  2. Back to Agent Command Center\n› 1. Trust and continue",
            ),
            ("  /tmp/codex-trust-probe", "  ~/elsewhere"),
            ("  /tmp/codex-trust-probe", "  /tmp/codex-\n  trust-probe"),
            ("  Folder access", "  Tool output"),
            ("will be saved.", "will be kept."),
            (
                "enter continue · esc back",
                "enter continue · esc back · a always",
            ),
        ] {
            let drifted = frame.replacen(from, to, 1);
            assert_ne!(drifted, frame, "{from:?} must occur");
            let found = codex(&drifted).unwrap_or_else(|| panic!("{to:?} is still named"));
            assert_eq!(found.trust, None, "{from:?} -> {to:?}");
        }
    }

    /// The codex composer guard reads BOLD `›` only, so on the plain captures
    /// the detector takes it cannot see a live composer: the anchor is the
    /// hint row as the LAST non-blank row. The whole modal quoted above a live
    /// codex composer and footer is therefore not a prompt at all.
    #[test]
    fn the_codex_modal_quoted_above_a_live_codex_composer_is_not_a_prompt() {
        let modal = codex_trust("80x24");
        let live = [
            "",
            "› Ask Codex to do anything",
            "",
            "  GPT-6.1-Sol high · /tmp/codex-trust-probe · Context 0% used",
            "  ← for agents · ? for shortcuts",
        ];
        let quoted = format!("{}\n{}", modal.trim_end(), live.join("\n"));
        assert_eq!(codex(&quoted), None);
        // Tail rows of a modal that does not end on its hint: not one either.
        let trailing = format!("{}\n  status", modal.trim_end());
        assert_eq!(codex(&trailing), None);
    }

    /// Composed claude frames, idle and busy: a composer is not a prompt.
    #[test]
    fn no_composed_claude_frame_is_read_as_a_human_only_prompt() {
        for name in [
            "claude-idle-167x40",
            "claude-resumed-idle-149x37",
            "claude-busy-167x40",
            "claude-busy-nbsp-tip-101x41",
        ] {
            assert_eq!(
                claude(&claude_frame(&format!("harness-state/{name}.txt"))),
                None,
                "{name}"
            );
        }
    }

    /// The whole modal, anchor included, QUOTED above a live claude composer.
    /// Only the composer guard stands between this and a named seat.
    #[test]
    fn the_claude_modal_quoted_above_a_live_composer_is_not_a_prompt() {
        let rule = "─".repeat(80);
        let modal = [
            rule.as_str(),
            " Accessing workspace:",
            " Quick safety check: Is this a project you created or one you trust?",
            " ❯ No, exit",
            "   Yes, I trust this folder",
            " Enter to confirm · Esc to cancel",
        ];
        let composer = [rule.as_str(), "❯ ", rule.as_str(), "  🧠 Opus 5.5 (xhigh)"];
        assert!(claude(&buffer(&modal)).is_some(), "the modal alone is one");
        let quoted: Vec<&str> = modal.iter().chain(composer.iter()).copied().collect();
        assert_eq!(claude(&buffer(&quoted)), None);
    }

    /// The ANCHOR. Question, selection, sibling and hint are all prose a
    /// transcript can carry with no composer under it; the title directly
    /// under a full-width rule is the modal's own. Each case breaks it once.
    #[test]
    fn a_claude_modal_without_its_title_under_a_full_width_rule_is_not_a_prompt() {
        let rule = "─".repeat(80);
        let indented = format!("  {}", "─".repeat(78));
        let short = "─".repeat(40);
        let title = " Accessing workspace:";
        let body = [
            " Quick safety check: Is this a project you created or one you trust? (Like your",
            " ❯ No, exit",
            "   Yes, I trust this folder",
            "",
            " Enter to confirm · Esc to cancel",
        ];
        let with = |head: &[&str]| {
            let rows: Vec<&str> = head.iter().chain(body.iter()).copied().collect();
            claude(&buffer(&rows))
        };
        assert!(with(&[&rule, title]).is_some(), "the anchored shape is one");
        assert_eq!(with(&[]), None, "no title and no rule");
        assert_eq!(with(&[title]), None, "a title under no rule");
        assert_eq!(with(&[&rule]), None, "a rule with no title");
        assert_eq!(with(&[&rule, "", title]), None, "a rule not DIRECTLY above");
        assert_eq!(with(&[&indented, title]), None, "an indented rule");
        assert_eq!(with(&[&short, title]), None, "a rule narrower than a row");
        let below = [body[0], &rule, title, body[1], body[2], body[4]];
        assert_eq!(claude(&buffer(&below)), None, "a title below the question");
    }

    /// claude's WINDOW, measured: rule to hint is 17 rows at 80x24, and the
    /// rule — the anchor's top — must sit inside the window. At its first row
    /// it latches; one row further up it does not.
    #[test]
    fn a_claude_modal_whose_rule_is_on_the_window_edge_latches_and_one_row_past_it_does_not() {
        let frame = claude_frame("claude-trust/claude-trust-modal-80x24.txt");
        let rows: Vec<&str> = frame.lines().collect();
        let rule = rows.iter().position(|row| row.starts_with('─'));
        let hint = rows.iter().rposition(|row| !row.trim().is_empty());
        let (Some(rule), Some(hint)) = (rule, hint) else {
            panic!("the fixture carries a rule and a hint");
        };
        assert_eq!(hint - rule + 1, 17, "the measured span");
        let pad = |extra: usize| {
            let mut modal = rows[rule..=hint].to_vec();
            while modal.len() < CLAUDE_WINDOW + extra {
                modal.push("status row");
            }
            buffer(&modal)
        };
        assert!(
            claude(&pad(0)).is_some(),
            "the rule on the window's first row"
        );
        assert_eq!(claude(&pad(1)), None, "one row further up it is out");
    }

    /// trustfix survivors: the measured home block with claude's hooks rows
    /// (claude 2.1.330, captured) is the `HomeSettings` sighting and reports
    /// exactly those two rows; the plain home block reports none.
    #[test]
    fn the_home_hooks_block_reports_its_hooks_and_source_rows() {
        let hooks = include_str!(
            "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt"
        );
        let found = super::human_prompt_class(hooks, "claude").expect("named");
        let sighting = found.trust.as_ref().expect("a measured home block");
        assert_eq!(sighting.variant, super::TrustVariant::HomeSettings);
        assert_eq!(sighting.folder, "/tmp/claude-home-trust-probe");
        assert_eq!(
            sighting.block,
            "⚠ This folder configures hooks that can run commands without asking, declared in .claude/settings.json\n\
             Trusting this folder loads .claude/settings.json (runs commands).",
            "the settings reader owns the home hooks block"
        );
        assert_eq!(
            super::answer_prompt(hooks, "claude").and_then(|prompt| prompt.trust),
            found.trust,
            "the answer reads the sighting the watchdog named"
        );
        assert_eq!(
            found.warnings,
            [
                "⚠ This folder configures hooks that can run commands without asking, declared in .claude/settings.json",
                "Trusting this folder loads .claude/settings.json (runs commands).",
            ]
        );
        let plain = include_str!(
            "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-default-108x44.txt"
        );
        let found = super::human_prompt_class(plain, "claude").expect("named");
        assert_eq!(
            found.trust.as_ref().map(|sighting| sighting.variant),
            Some(super::TrustVariant::Home)
        );
        assert!(found.warnings.is_empty(), "{:?}", found.warnings);
    }

    #[test]
    fn the_narrow_plain_home_block_remains_answerable() {
        let frame = include_str!(
            "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-default-80x24.txt"
        );
        let prompt = super::human_prompt_class(frame, "claude").expect("named folder trust");
        assert_eq!(prompt.kind, super::DialogKind::FolderTrust);
        let sighting = prompt.trust.expect("the measured home block is answerable");
        assert_eq!(sighting.variant, super::TrustVariant::Home);
        assert_eq!(sighting.folder, "/tmp/claude-home-trust-probe");
        assert!(prompt.warnings.is_empty(), "{:?}", prompt.warnings);
    }

    #[test]
    fn a_split_security_guide_in_the_home_hooks_block_is_report_only() {
        let captured = include_str!(
            "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt"
        );
        let measured = super::human_prompt_class(captured, "claude").expect("measured prompt");
        assert!(
            measured.trust.is_some(),
            "control: the captured home hooks block is answerable"
        );
        let split = captured.replacen("\n Security guide\n", "\n Security\n guide\n", 1);
        assert_ne!(split, captured, "setup: split the guide row");

        let found = super::human_prompt_class(&split, "claude").expect("named folder trust");
        assert_eq!(found.kind, super::DialogKind::FolderTrust);
        assert_eq!(
            found.trust, None,
            "an unmeasured guide layout must not be answerable"
        );
        assert!(
            found
                .differs
                .as_deref()
                .is_some_and(|reason| reason.contains("dialog differs from the measured one")),
            "named with a reason: {:?}",
            found.differs
        );
    }

    /// trustfix survivors: the operator line of a differing block names its
    /// reason and where to answer it, then each warning; a measured block keeps
    /// the label and action line.
    #[test]
    fn the_startup_notice_names_a_differing_block_with_its_reason() {
        let mut prompt = super::HumanPrompt {
            kind: super::DialogKind::FolderTrust,
            warnings: vec!["w1".to_owned()],
            question: "q".to_owned(),
            keys: "k".to_owned(),
            trust: None,
            dismiss: false,
            differs: Some("dialog differs from the measured one (claude 2.1.330): x".to_owned()),
        };
        assert_eq!(
            prompt.startup_notice().as_deref(),
            Some(
                "folder trust: dialog differs from the measured one (claude 2.1.330): x; \
                 attach to answer it in the pane — w1"
            )
        );
        prompt.differs = None;
        assert_eq!(
            prompt.startup_notice().as_deref(),
            Some("folder trust — attach to review and answer — w1")
        );
        prompt.kind = super::DialogKind::InformationPanel;
        assert_eq!(prompt.startup_notice(), None);
    }

    /// trustfix survivors: a home block that is not measured is named against
    /// its closest measured shape: the plain one when the access paragraph is
    /// not the home one, the hooks shape when it draws more paragraphs than the
    /// bare home block, else the bare home block.
    #[test]
    fn a_differing_home_block_is_named_against_its_closest_shape() {
        let home = include_str!(
            "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-default-108x44.txt"
        );
        let hooks = include_str!(
            "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt"
        );
        let reason = |label: &str, frame: &str| {
            super::human_prompt_class(frame, "claude")
                .and_then(|found| found.differs)
                .unwrap_or_else(|| panic!("{label}: named with a reason"))
        };
        let access = home.replace(
            " Claude Code'll be able to read, edit, and execute files here. This is your home folder, so Yes lasts for\n this session only.",
            " Claude Code'll be able to read files here.",
        );
        assert_ne!(access, home, "setup: the access paragraph changed");
        let why = reason("access", &access);
        assert!(
            why.contains("not \"Claude Code'll be able to read, edit, and execute files here.\""),
            "against the plain block: {why}"
        );
        let longer = hooks.replace(
            "configures hooks that can run",
            "configures hooks that may run",
        );
        assert_ne!(longer, hooks, "setup: the hooks row changed");
        let why = reason("longer", &longer);
        assert!(
            why.contains("not \"…der configures hooks that can run commands without a…\""),
            "against the hooks shape: {why}"
        );
        let same = home.replace(" Security guide", " Security guides");
        assert_ne!(same, home, "setup: the last paragraph changed");
        let why = reason("same", &same);
        assert!(
            why.contains("reads \"Security guides\", not \"Security guide\""),
            "against the bare home block: {why}"
        );
    }

    /// trustfix survivor: a settings block with a second run of rows between
    /// the folder and the question is not the measured layout and is never a
    /// sighting, even when both runs look like folders.
    #[test]
    fn a_second_folder_run_is_never_a_settings_sighting() {
        let frame =
            include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-settings-80x24.txt");
        let measured = super::human_prompt_class(frame, "claude").expect("named");
        assert!(
            measured.trust.is_some(),
            "control: the measured block is a sighting"
        );
        let doubled = frame.replace(
            " /tmp/claude-trust-probe\n",
            " /tmp/claude-trust-probe\n\n /tmp/claude-trust-probe/other\n",
        );
        assert_ne!(doubled, frame, "setup: a second run was drawn");
        let found = super::human_prompt_class(&doubled, "claude");
        assert_eq!(found.and_then(|found| found.trust), None);
        let intro = frame.replace("well-known open source", "well known open source");
        assert_ne!(intro, frame, "setup: the intro paragraph changed");
        let found = super::human_prompt_class(&intro, "claude");
        assert_eq!(found.and_then(|found| found.trust), None, "a changed intro");
        let option = frame.replace("Yes, I trust this folder", "Yes, trust this folder");
        assert_ne!(option, frame, "setup: an option row changed");
        let found = super::human_prompt_class(&option, "claude");
        assert_eq!(
            found.and_then(|found| found.trust),
            None,
            "a changed option"
        );
    }

    /// trustfix survivor: an `.mcp.json` source is the decisive reason, ahead
    /// of the elided permission list the same capture draws.
    #[test]
    fn an_mcp_source_is_named_before_its_elided_list() {
        let frame =
            include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-mcp40-80x24.history.txt");
        let found = super::human_prompt_class(frame, "claude").expect("named");
        assert_eq!(found.trust, None);
        let why = found.differs.expect("named with a reason");
        assert!(
            why.contains("loads more than .claude/settings.json") && why.contains(".mcp.json"),
            "{why}"
        );
    }

    /// trustfix survivors: rows measured only apart, here the hooks warning
    /// and its "(runs commands)" source without the permissions warning they
    /// were captured with, are named and never answered (lead ruling
    /// 2026-11-24).
    #[test]
    fn rows_never_captured_together_are_named() {
        let frame = include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-hooks-80x50.txt");
        let control = super::human_prompt_class(frame, "claude").expect("named");
        assert!(
            control.trust.is_some(),
            "control: the captured block is a sighting"
        );
        let start = frame
            .find(" ⚠ This folder pre-approves")
            .expect("setup: permissions");
        let hooks = frame
            .find(" ⚠ This folder configures hooks")
            .expect("setup: hooks");
        let synthesized = format!("{}{}", &frame[..start], &frame[hooks..]);
        let found = super::human_prompt_class(&synthesized, "claude").expect("named");
        assert_eq!(found.trust, None);
        let why = found.differs.expect("named with a reason");
        assert!(why.contains("never measured together"), "{why}");
    }

    /// trustfix survivor: a wrapped folder joins only from printable-ASCII
    /// fragments; a space at the measured column length is not a fragment.
    #[test]
    fn a_wrapped_folder_joins_only_printable_ascii_fragments() {
        let frame = include_str!(
            "../../tests/fixtures/dialogseat/claude-2.1.330-settings-40x12.history.txt"
        );
        let measured = super::human_prompt_class(frame, "claude").expect("named");
        assert_eq!(
            measured
                .trust
                .as_ref()
                .map(|sighting| sighting.folder.as_str()),
            Some("/tmp/ae-dialog-probe/scrubbed-dir/project"),
            "control: the measured wrap joins"
        );
        let spaced = frame.replace(
            " /tmp/ae-dialog-probe/scrubbed-dir/proj\n",
            " /tmp/ae-dialog-probe/scrubbed dir/proj\n",
        );
        assert_ne!(spaced, frame, "setup: the first fragment changed");
        let found = super::human_prompt_class(&spaced, "claude");
        assert_eq!(found.and_then(|found| found.trust), None);
    }

    /// trustfix survivors: an arbitrary split of a folder at a width with no
    /// measured wrap is never joined, and a permission list off the measured
    /// grammar (an extra entry, a leading "and") is never answered.
    #[test]
    fn unmeasured_wraps_and_lists_are_never_settings_sightings() {
        let frame =
            include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-settings-80x24.txt");
        let sighted =
            |text: &str| super::human_prompt_class(text, "claude").and_then(|found| found.trust);
        assert!(
            sighted(frame).is_some(),
            "control: the measured block is a sighting"
        );
        for (label, from, to) in [
            (
                "split",
                " /tmp/claude-trust-probe\n",
                " /tmp/claude-\n trust-probe\n",
            ),
            (
                "extra entry",
                "   Bash(ls:*)\n",
                "   Bash(ls:*), Bash(pwd)\n",
            ),
            ("leading and", "   Bash(ls:*)\n", "   and Bash(ls:*)\n"),
        ] {
            let changed = frame.replace(from, to);
            assert_ne!(changed, frame, "setup: {label}");
            assert_eq!(sighted(&changed), None, "{label}");
        }
    }

    /// trustfix survivors: the permission-list grammar entry by entry. Tool
    /// names may carry `_` and `-`, a rule may nest parentheses; a name that
    /// starts with a digit, entries without the final "and", or an "and"
    /// before an entry that is not the last are not the measured list.
    #[test]
    fn the_permission_list_grammar_is_the_measured_one() {
        let frame =
            include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-settings-80x24.txt");
        let header = " ⚠ This folder pre-approves 1 tool permission in .claude/settings.json:\n";
        assert!(frame.contains(header), "setup: the one-entry header");
        let drawn = |count: u32, list: &str| {
            let noun = if count == 1 {
                "permission"
            } else {
                "permissions"
            };
            let changed = frame
                .replace(
                    header,
                    &format!(" ⚠ This folder pre-approves {count} tool {noun} in .claude/settings.json:\n"),
                )
                .replace("   Bash(ls:*)\n", &format!("   {list}\n"));
            super::human_prompt_class(&changed, "claude").and_then(|found| found.trust)
        };
        for (count, list) in [
            (1, "mcp__server__tool_name"),
            (1, "Web-Fetch(domain:example.com)"),
            (1, "Bash(echo (nested))"),
            (3, "Bash(a), Bash(b), and Bash(c)"),
        ] {
            assert!(drawn(count, list).is_some(), "measured: {list}");
        }
        for (count, list) in [
            (1, "1Bash(ls:*)"),
            (2, "Bash(ls:*), Bash(pwd)"),
            (3, "Bash(a), and Bash(b), and Bash(c)"),
            (2, "Bash(a), and Bash(b)x"),
            (1, "Bash(unclosed"),
        ] {
            assert!(drawn(count, list).is_none(), "not measured: {list}");
        }
    }
}
