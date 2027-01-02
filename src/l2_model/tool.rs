//! The seven agent-tool adapters: one capability row per supported harness.
//!
//! Callers classify a profile once, then query its row. Strategy enums keep the
//! mechanics in their owning modules without making those modules classify
//! tools again.

use crate::effort::Level;

/// Which harness a command launches — the seven ae models, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
    /// Gemini CLI.
    Gemini,
    /// Antigravity CLI (`agy`).
    Agy,
    /// Grok Build.
    Grok,
    /// Muse Code.
    Muse,
    /// `OpenCode`.
    OpenCode,
    /// Anything else, or a command with no classifiable binary.
    Unknown,
}

/// Which session-flag grammar a command uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionFlags {
    /// Long `--session-id`, `--resume`, and `--continue` flags.
    Common,
    /// `--conversation` (also `--resume` or `-r`) and `--continue` (also `-c`).
    Conversation,
    /// Common flags plus `-s`, `-r`, `-c`, `--fork` and `--fork-session`.
    ShortAliases,
}

/// How an ae-generated id reaches a fresh launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdStyle {
    /// Strip this grammar, then append the flag and id.
    Flag {
        flag: &'static str,
        grammar: SessionFlags,
    },
    /// The harness creates its own id after launch.
    None,
}

/// How workspace context reaches the harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContextChannel {
    /// Append context through this system-prompt flag.
    SystemPromptFlag(&'static str),
    /// Set Codex-compatible developer instructions and the registration task.
    DeveloperInstructions,
    /// Send context as a user turn, optionally through a flag.
    UserTurn { flag: Option<&'static str> },
    /// Point the harness at generated instruction/config files.
    ConfigFile,
    /// No context channel is known.
    None,
}

/// How the final create/resume command carries environment changes and an
/// optional inline first turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandForm {
    /// Remove Claude nesting variables and disable prompt suggestions.
    SanitizedEnvironment,
    /// Preserve the command and append a non-empty first turn.
    InlinePrompt,
    /// Preserve the command and never append an inline turn.
    NoInlinePrompt,
}

/// The tool-created first user turn needed before any assigned work starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InitialTurn {
    /// Ask Codex to register its session id once, then wait.
    RegisterSessionId,
    /// No tool-created first turn.
    None,
}

/// How a harness implements a slim launch.
/// Each new form also needs its own launch flags, resume proof and startup token reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlimSpec {
    /// Exclude instruction files and restrict tools through Claude settings and flags.
    Claude,
    /// Keep the account home and restrict instructions and tools with launch overrides.
    Codex,
    /// This harness has no slim form.
    None,
}

/// Static launch behaviour for one harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaunchSpec {
    /// The grammar removed before ae appends fresh or resume state.
    pub(crate) session_flags: SessionFlags,
    /// How a fresh launch receives an ae-generated id.
    pub(crate) id: IdStyle,
    /// How workspace context reaches the harness.
    pub(crate) context: ContextChannel,
    /// Environment and inline-prompt command composition.
    pub(crate) command: CommandForm,
    /// A first user turn needed before assigned work starts.
    pub(crate) initial_turn: InitialTurn,
    /// The slim launch strategy, independent of the seat's requested mode.
    pub(crate) slim: SlimSpec,
}

impl LaunchSpec {
    /// Whether this harness accepts ae's conversation id on a fresh launch.
    pub(crate) const fn takes_session_id(self) -> bool {
        matches!(self.id, IdStyle::Flag { .. })
    }
}

/// A permission or model question during a turn. Only a person may answer.
/// See `tests/fixtures/prompt224/` for the live dialogs and quoted screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnDialog {
    /// A single numbered question under a rule, with key hints above the status.
    Picker {
        title: &'static str,
        prefix: &'static str,
        hint: &'static str,
        status: &'static str,
    },
    /// A heading on one or more rails, above no live input box.
    Heading {
        rail: char,
        box_end: &'static str,
        permission: [&'static str; 2],
        question: &'static str,
    },
    /// A key hint on the last non-blank row. The options can be off screen.
    Footer {
        select: &'static str,
        permission: &'static str,
        question: [&'static str; 2],
        save: [&'static str; 2],
        input_edges: [char; 2],
        feedback: &'static str,
        answer: &'static str,
        back: &'static str,
    },
}

/// A trust question clipped at the pane edge, with the key on each choice row.
pub(crate) struct ClippedTrust {
    pub(crate) question: &'static str,
    pub(crate) shortest: &'static str,
    pub(crate) choices: [&'static str; 2],
}

/// A startup decision only the person at the pane may make.
pub(crate) struct Consent {
    pub(crate) kind: crate::watchdog::DialogKind,
    pub(crate) title: &'static str,
    pub(crate) choices: [&'static str; 2],
    pub(crate) selected: char,
    pub(crate) hint: &'static str,
}

/// The choice between a saved summary and the full conversation on resume.
/// The age setting prevents the question. The screen only warrants a notice.
pub(crate) struct ResumeQuestion {
    pub(crate) age_default: (&'static str, &'static str),
    pub(crate) explanation: &'static str,
    pub(crate) options: &'static str,
    pub(crate) selected: char,
    pub(crate) hint: &'static str,
}

/// How exact and fallback resume commands are composed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeForm {
    /// Strip the harness's session grammar, then append an exact flag/id
    /// pair. The fallback is not a flag at all: every fallback is a fresh
    /// start composed by `launch::inject_session_id`, so this form owns the
    /// exact half alone.
    StrippedExact {
        grammar: SessionFlags,
        exact: &'static str,
    },
    /// Strip common flags, append an exact subcommand/id pair, and use the
    /// stripped fresh start as fallback. `after` names the flags whose
    /// `flag value` pairs ride BEHIND the id: the harness drops them written
    /// before its subcommand (codex's `-c`, measured 0.159.2), so an empty
    /// list keeps the whole command where it was.
    Subcommand {
        grammar: SessionFlags,
        command: &'static str,
        after: &'static [&'static str],
    },
    /// Append an exact flag/id pair. The fallback is a fresh start composed
    /// by `launch::inject_session_id`: an unproven seat starts fresh rather
    /// than resuming a conversation ae cannot prove is its own.
    ExactOnly { exact: &'static str },
    /// Preserve the command for the exact form; the fallback is the stripped
    /// fresh start, like every other tool's.
    None,
}

/// Evidence the tool's own store must provide before exact resume is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreProbe {
    /// Claude's project-scoped transcript path.
    ProjectTranscript,
    /// Codex's dated rollout directories.
    DatedRollouts,
    /// Agy's flat conversation database directory.
    ConversationDatabase,
    /// The recorded id is the available evidence; no local store probe exists.
    RecordedId,
}

/// Whether one conversation of this harness can be MOVED between two accounts
/// of the same tool by copying files, and what that file set is.
///
/// The question `ae reseat` asks when the profile it moves a seat to runs the
/// SAME binary under a different config home: the conversation can travel only
/// if the tool keeps it as a portable set of ordinary files in that home.
///
/// Every row but claude's is [`CarrySpec::NotPortable`], and that is a
/// statement about EVIDENCE rather than about the tools: claude's portability
/// was measured (2026-09-19, claude 2.1.278 — a transcript copied into another
/// config home is found by `--resume <uuid>`, and the resume appends). codex
/// and muse look plausibly portable on paper and are UNMEASURED; agy, gemini
/// and opencode keep databases or stores ae has not characterized at all. An
/// unmeasured tool takes the seed path, which is what it did before this
/// existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CarrySpec {
    /// No measured portable file set: a move to another account starts a fresh
    /// conversation and the successor is handed the seed pack.
    NotPortable,
    /// Claude's store: one transcript at `projects/<cwd key>/<uuid>.jsonl`,
    /// with uuid-keyed sidecars beside it and at the store root.
    ProjectTranscript,
}

/// Static resume behaviour for one harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResumeSpec {
    /// How exact and fallback command lines are composed.
    pub(crate) form: ResumeForm,
    /// What evidence permits the exact form.
    pub(crate) probe: StoreProbe,
    /// Whether an exact resume of the SAME conversation takes another model or
    /// effort, so `ae reseat` within one account keeps it.
    pub(crate) keep: KeepSpec,
}

/// Which launch words an exact resume may change and still continue the SAME
/// conversation — measured per harness (2026-10-21: claude 2.1.306 `--resume`
/// with `--model`/`--effort`, codex 0.163.0 `resume` with `-m` and
/// `-c model_reasoning_effort=`, opencode 1.19.3 `-s` with `-m`; a codeword
/// from turn 1 recalled on the other model). Every other row is unmeasured, and
/// an unmeasured move seeds exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeepSpec {
    /// No measured resume across a model change.
    Unmeasured,
    /// The model flag spellings, and whether the effort setting may differ too.
    Measured {
        model_flags: &'static [&'static str],
        effort: bool,
    },
}

/// How a harness-created conversation id is found after launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureSpec {
    /// Verify the handshake/rollout by token; cwd/TUI are legacy no-token fallbacks.
    HandshakeRolloutOrTui,
    /// Scan project chat history.
    ChatHistory,
    /// Scan conversation databases or the CLI log.
    ConversationDatabaseOrLog,
    /// Ask the harness for its session list.
    SessionList,
    /// Scan Muse's dated session directories for the launch token.
    MuseDatedSessions,
    /// No post-launch capture is needed.
    None,
}

impl CaptureSpec {
    /// Whether the launch needs capture metadata and a detached capture.
    pub(crate) const fn is_needed(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Which observable input-box grammar a harness draws.
///
/// Public delivery probes accept this behaviour directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputModel {
    /// A prompt bounded by a structural bottom border.
    BorderDelimited,
    /// A styled prompt bounded by the rule that closes its box, or without one
    /// by the last blank row before its footer.
    StyleDelimited,
    /// No input-box grammar is modelled.
    Unmodelled,
}

impl InputModel {
    /// Whether ae can prove this input box idle or occupied.
    #[must_use]
    pub const fn is_modelled(self) -> bool {
        !matches!(self, Self::Unmodelled)
    }
}

/// How a harness folds a long paste into ONE chip, and what the chip counts.
/// A harness without a measured form has [`PasteChip::None`]: its pasted text
/// is proved as text or not at all. Measured over ae's own paste path, where
/// `paste-buffer -p` sends every LF as CR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteChip {
    /// No measured form.
    None,
    /// Claude Code 2.1.332 drew `[Pasted text #K +N lines]`. In 2.1.358 one
    /// break draws `+1 line`. Accept either noun when N matches the count of
    /// CR and LF characters (two for CRLF, one for a trailing break).
    /// With none the chip is `[Pasted text #K]`. K numbers the pastes of
    /// one conversation.
    Breaks,
    /// codex 0.172.0: `[Pasted Content N chars]`, N the Unicode scalar values
    /// pasted: no bytes, no UTF-16 units, a CRLF counts two.
    Scalars,
}

impl PasteChip {
    /// Whether `drawn` is exactly the chip this harness draws for `payload`.
    pub(crate) fn stands_for(self, drawn: &str, payload: &str) -> bool {
        match self {
            Self::None => false,
            Self::Breaks => {
                let breaks = payload.matches(['\r', '\n']).count();
                let Some(inner) = drawn
                    .strip_prefix("[Pasted text #")
                    .and_then(|rest| rest.strip_suffix(']'))
                else {
                    return false;
                };
                let number = if breaks == 0 {
                    Some(inner)
                } else {
                    inner
                        .strip_suffix(" line")
                        .or_else(|| inner.strip_suffix(" lines"))
                        .and_then(|rest| rest.strip_suffix(&format!(" +{breaks}")))
                };
                number.is_some_and(is_paste_number)
            }
            Self::Scalars => drawn == format!("[Pasted Content {} chars]", payload.chars().count()),
        }
    }
}

/// A paste's number as claude writes it: decimal, from 1, no leading zero.
fn is_paste_number(text: &str) -> bool {
    !text.starts_with('0') && !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Which drawn composer geometry an unmodelled readiness check looks for.
///
/// The CHOICE lives here, beside the markers it pairs with; the GEOMETRY
/// lives in [`crate::deliver::region`], the one dispatcher. A modelled tool
/// never reads this: its composer answers through [`InputModel`] instead.
///
/// Pub because [`Composed`] exposes it, and the public `wait_input_ready`
/// probe takes that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerAnchor {
    /// A `┃`-rail box closed by a `╹▀` edge (opencode's measured shape).
    HeavyRail,
    /// A `│`-rail `╭`/`╰╯` box (grok's measured shape).
    RoundedBox,
    /// A `>` prompt row fenced by two full-width `─` rules (agy's shape).
    RuledPrompt,
}

impl ComposerAnchor {
    /// The modal dialogs this composer's UI draws that ae refuses AND names.
    /// Keyed by the anchor because the heavy rail is opencode's own drawing,
    /// and the named dialogs are drawn by the same UI.
    #[must_use]
    pub const fn named_dialogs(self) -> &'static [NamedDialog] {
        match self {
            Self::HeavyRail => &[OPENCODE_HIGHLIGHTS],
            Self::RoundedBox | Self::RuledPrompt => &[],
        }
    }
}

/// A modal dialog ae recognizes by its drawn identity: it refuses readiness
/// while the dialog is open and names it in the refusal. Unlike
/// [`DialogSig`], this matches a TITLE, because a refusal can name only a
/// dialog it can identify. The title alone is transcript text, so a footer
/// row of the same panel, aligned to the header's columns, must corroborate
/// it. A capture that quotes both rows with the panel's exact spacing reads
/// as the dialog: that refusal is conservative and accepted.
///
/// Pub because [`ComposerAnchor::named_dialogs`] exposes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedDialog {
    /// How a refusal names the dialog.
    pub name: &'static str,
    /// The literal the header row starts its title with.
    pub title: &'static str,
    /// The close label the header row draws after the title, right-aligned
    /// to the panel's content edge.
    pub close: &'static str,
    /// The blank cells the panel draws between its content edge and its
    /// border on the right. Every header and footer row ends its right label
    /// with them, which prose quoting the rows does not.
    pub pad: usize,
    /// The footer rows the panel can draw below its header; one must match.
    pub footers: &'static [DialogFooter],
}

/// One footer row of a [`NamedDialog`], placed by the header's columns.
///
/// Pub because [`NamedDialog`] exposes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogFooter {
    /// The label starting at the title's column; empty when the footer draws
    /// nothing on the left.
    pub left: &'static str,
    /// The label on the right, ending `right_inset` cells before the header's
    /// close label ends.
    pub right: &'static str,
    /// How many cells the right label ends before the close label's end. The
    /// right label draws them blank, and the panel's `pad` after them.
    pub right_inset: usize,
}

/// opencode's release-highlights dialog, DERIVED from source, not measured
/// on a live pane: v2.3.2 (`c0ad18b402eb2827fc1ee71c171b1177b3fc02d1`),
/// `packages/tui/src/component/dialog-highlights.tsx` and
/// `packages/tui/src/ui/dialog.tsx`. No incident frame was saved. The
/// header draws `What's new in <version>` and the `esc` close label on one
/// row. The legacy footer draws `scroll ↑/↓` at the title column and an `ok`
/// button padded by 3 cells on the right. The new-design footer draws
/// `ok enter` ending at the close label's column. The dialog layout's 3-cell
/// inset is the blank padding after each row's right label. Startup opens it
/// once per version, centered over the home prompt, and Enter closes it.
const OPENCODE_HIGHLIGHTS: NamedDialog = NamedDialog {
    name: "OpenCode's \"What's new\" release-highlights dialog",
    title: "What's new in ",
    close: "esc",
    pad: 3,
    footers: &[
        DialogFooter {
            left: "scroll ↑/↓",
            right: "ok",
            right_inset: 3,
        },
        DialogFooter {
            left: "",
            right: "ok enter",
            right_inset: 0,
        },
    ],
};

/// The question row of Claude Code's first-run cloud-memory dialog, from the
/// 2026-12-18 incident report ("Turn on cloud memory for local sessions?"). No
/// frame was saved and none was measured, so this row is all ae reads of it.
const CLAUDE_CLOUD_MEMORY_QUESTION: &str = "Turn on cloud memory for local sessions?";

/// How a refusal names that dialog.
const CLAUDE_CLOUD_MEMORY: &str =
    "Claude Code's \"Turn on cloud memory for local sessions?\" dialog";

/// The whole unmodelled composed signal: the markers AND the geometry that
/// owns them. One value so the two can never be mismatched at a call site.
///
/// Pub because the public `wait_input_ready` probe takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Composed {
    /// Which drawn structure the markers must sit inside.
    pub anchor: ComposerAnchor,
    /// Literals that prove the UI has COMPOSED, tested INSIDE the anchor. For
    /// [`ComposerAnchor::RoundedBox`] and [`ComposerAnchor::RuledPrompt`] the
    /// composer must also hold no draft: the box, the fence and the marker
    /// outlive a human's unsent text, so the marker alone would paste into it.
    /// For [`ComposerAnchor::HeavyRail`] the composer must hold no draft
    /// either, but NO marker presence is required: a seat with history draws
    /// the same box with an empty interior and no placeholder, so the markers
    /// here only name the placeholder PREFIX an empty interior may carry.
    pub markers: &'static [&'static str],
    /// The modal-dialog CHROME that refuses readiness: a header row carrying
    /// the dismiss word with the body row below it, whatever the dialog's
    /// title — a dialog open anywhere above the box refuses even when the box
    /// itself is drawn and empty.
    pub dialog: DialogSig,
}

/// One tool's modal-dialog refusal signal: the chrome whose open state
/// refuses readiness although the composer is drawn and empty. Titles are
/// deliberately NOT matched: the dialog family is open (pickers exist
/// unmeasured), so a title list would be one drift point per dialog. A dialog
/// with no Search body that ae must also NAME is a [`NamedDialog`] instead.
///
/// Pub because [`Composed`] exposes it, and the public `wait_input_ready`
/// probe takes that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogSig {
    /// The dismiss affordance a dialog header row carries.
    pub dismiss: &'static str,
    /// The body row that must follow a matched header within [`DialogSig::gap`]
    /// rows, so a transcript mention of the dismiss word alone never refuses.
    pub body: &'static str,
    /// How many rows below the header the body may sit.
    pub gap: usize,
}

impl DialogSig {
    /// No measured dialog chrome: nothing is ever refused on its account.
    pub const NONE: Self = Self {
        dismiss: "",
        body: "",
        gap: 0,
    };

    /// Whether this carries no dialog signal.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.dismiss.is_empty() || self.body.is_empty()
    }
}

impl Composed {
    /// No usable composed signal: readiness REFUSES visibly rather than
    /// pasting into a frame ae cannot read. The anchor is unread when the
    /// markers are empty.
    pub const NONE: Self = Self {
        anchor: ComposerAnchor::HeavyRail,
        markers: &[],
        dialog: DialogSig::NONE,
    };

    /// Whether this carries no usable composed signal.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.markers.is_empty()
    }
}

/// Input-readiness and first-turn behaviour for one harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InputSpec {
    /// The grammar used to observe the input box.
    pub(crate) model: InputModel,
    /// The chip this harness folds a long paste into.
    pub(crate) paste_chip: PasteChip,
    /// The whole unmodelled composed signal: the markers AND the drawn
    /// geometry that owns them ([`Composed`]). Each marker is tested INSIDE
    /// the bottom-most composer structure
    /// ([`crate::deliver::region::composed_ui`]), so a stray occurrence in a
    /// transcript or a modal never counts. [`Composed::NONE`] is a tool with
    /// no usable composed signal: its readiness REFUSES visibly rather than
    /// pasting into a frame ae cannot read. Read only by the unmodelled
    /// readiness arm; a modelled composer answers through [`InputModel`]
    /// instead.
    pub(crate) composed: Composed,
    /// Whether launch waits for the harness process to replace the pane shell.
    pub(crate) wait_for_process: bool,
    /// Whether a resumed seat receives its initial turn through a paste.
    pub(crate) paste_initial_on_resume: bool,
}

/// Which local vendor state, if any, can provide quota observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuotaSource {
    /// Claude Code's cached usage snapshot.
    ClaudeCache,
    /// Codex rollout response records.
    CodexRollouts,
    /// The grok CLI's shared debug log, read only for its one billing record.
    GrokLog,
    /// No verified local quota source exists.
    Unsupported,
}

/// Static quota discovery behaviour for one harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuotaSpec {
    /// Client-owned source shape.
    pub(crate) source: QuotaSource,
    /// Whether a window's qualifier names a model, so a window can bind one
    /// model family alone. Codex spells its plan there and scopes nothing.
    pub(crate) qualifier_is_model: bool,
    /// Environment assignment that relocates the client's config home.
    pub(crate) config_home_env: Option<&'static str>,
    /// Client config home relative to the operator home.
    pub(crate) default_home: Option<&'static str>,
    /// Operator action or reason shown when local quota is unsupported.
    pub(crate) unsupported_hint: Option<&'static str>,
    /// A subscription plan whose usage ae may ask the vendor for, only once
    /// the operator opts in, for a profile routed through that plan.
    pub(crate) plan: Option<PlanRoute>,
}

/// How a profile names a subscription plan's model route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanRoute {
    /// The flags that carry the model.
    pub(crate) model_flags: &'static [&'static str],
    /// The model prefix that routes through the plan; a model must follow it.
    pub(crate) prefix: &'static str,
}

impl PlanRoute {
    /// Whether `command` names exactly one model, and that model is routed
    /// through this plan.
    pub(crate) fn routes(&self, command: &str) -> bool {
        crate::launch_cmd::sole_flag_value(command, self.model_flags).is_some_and(|model| {
            model
                .strip_prefix(self.prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
    }
}

/// Which local transcript shape, if any, can provide usage observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UsageSource {
    /// Claude Code parent and subagent transcripts.
    ClaudeTranscripts,
    /// Codex cumulative rollout events.
    CodexRollout,
    /// No usage adapter exists yet.
    Unsupported,
}

/// Static usage discovery behaviour for one harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UsageSpec {
    /// Client-owned transcript shape.
    pub(crate) source: UsageSource,
}

/// Which reader turns one line stream into board rows. Each is a format, and
/// the reader itself stays with the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoardParser {
    /// Claude Code transcript records.
    Claude,
    /// Codex rollout records.
    Codex,
    /// The agy history file.
    Agy,
    /// Grok `updates.jsonl` records.
    Grok,
    /// Muse `session.jsonl` records.
    Muse,
}

/// Where a seat's stream lives. Each names a store shape; the path work stays
/// with the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoardLocator {
    /// The parent transcript under the recorded project store.
    ProjectTranscripts,
    /// A rollout found by its id under the recorded sessions root.
    RolloutScan,
    /// `updates.jsonl` under the fixed home's session directories.
    UpdatesScan,
    /// A dated `session.jsonl` under the fixed home.
    SessionFileScan,
    /// One history file in the fixed home, shared by every conversation.
    SharedHistoryFile,
}

/// A second source that carries the replies the stream does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepliesLeg {
    /// The agy brain transcript: read once, before the history read.
    AgyBrain,
}

/// What a follow does at the end of a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoardFollow {
    /// Commits what it read.
    Tail,
    /// With assistant replies on, holds an unfinished assistant turn at its
    /// first chunk and replays it whole.
    HoldOpenAssistantTurn,
}

/// A conversation the board reads as a line stream through its one door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BoardStream {
    /// Where the stream lives.
    pub(crate) locator: BoardLocator,
    /// The format of the stream.
    pub(crate) parser: BoardParser,
    /// The second source, if replies have one.
    pub(crate) replies_leg: Option<RepliesLeg>,
    /// What a follow does at the end of the stream.
    pub(crate) follow: BoardFollow,
}

/// How the board reads this harness's conversation, or why it does not.
///
/// Values only: a row names no board code, so this module never depends on the
/// board, and usage support decides nothing here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoardSpec {
    /// A file the board streams and can follow.
    Stream(BoardStream),
    /// A snapshot the harness's own CLI exports. No file, nothing to follow.
    Export {
        /// The steady coverage row a follow reports.
        steady: &'static str,
    },
    /// The board does not read this harness; `reason` is the coverage row.
    Unsupported {
        /// The coverage row's text.
        reason: &'static str,
    },
}

/// How ae treats a harness's live model alongside its model flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelSpec {
    /// ae cannot read this harness's live model: no flag spelling is known and
    /// its seats are reported drift-unknown.
    Unobserved,
    /// ae reads the flag and reports the observed model, but never injects it:
    /// the scraped text is a display label, not a value drawn from the flag's
    /// own vocabulary.
    ReportOnly(&'static [&'static str]),
    /// The scraped text is drawn from the flag value's own vocabulary (a
    /// harness id), so ae may replay an observed model into the flag on resume.
    Replayable(&'static [&'static str]),
}

impl ModelSpec {
    /// The model flag spellings ae may READ in a profile command.
    pub(crate) const fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Unobserved => &[],
            Self::ReportOnly(flags) | Self::Replayable(flags) => flags,
        }
    }

    /// Whether ae observes this harness's live model at all.
    pub(crate) const fn observes(self) -> bool {
        !matches!(self, Self::Unobserved)
    }

    /// Whether an observation may be replayed into the flag on resume.
    pub(crate) const fn replays(self) -> bool {
        matches!(self, Self::Replayable(_))
    }
}

/// How a profile command spells this harness's reasoning effort — data only;
/// the one grammar reading it is [`crate::launch_cmd::effort_flag`]. Only a
/// spelling MEASURED for its harness is listed; every other row is
/// `Unsupported`, and ae derives no effort twin there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffortSpec {
    /// ae reads and rewrites no effort for this harness.
    Unsupported,
    /// A dedicated flag, split (`--effort high`) or joined (`--effort=high`).
    Flag {
        /// The flag spellings.
        names: &'static [&'static str],
        /// The levels the flag takes.
        vocabulary: &'static [Level],
        /// The variable that overrides the flag: a command whose prefix sets
        /// or unsets it proves no level.
        env: Option<&'static str>,
    },
    /// A config override, `-c key=level` or, long spellings only,
    /// `--config=key=level`.
    ConfigPair {
        /// The override flag spellings.
        flags: &'static [&'static str],
        /// The config key.
        key: &'static str,
        /// The levels the key takes.
        vocabulary: &'static [Level],
    },
}

impl EffortSpec {
    /// Whether ae reads this harness's effort at all.
    pub(crate) const fn supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }

    /// The levels this harness's effort setting takes.
    pub(crate) const fn vocabulary(self) -> &'static [Level] {
        match self {
            Self::Unsupported => &[],
            Self::Flag { vocabulary, .. } | Self::ConfigPair { vocabulary, .. } => vocabulary,
        }
    }
}

/// A harness's facts-only argv spellings ([`ToolKind::fact_spelling`]): what
/// [`crate::profile::facts`] describes, never what a launch, drift or resume reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FactSpelling {
    /// The model flag spellings, split or joined.
    pub(crate) model: &'static [&'static str],
    /// How the command spells an effort.
    pub(crate) effort: FactEffort,
    /// How the command names the route of a multi-provider harness.
    pub(crate) route: FactRoute,
    /// The model words this harness itself expands, with the exact catalog id of each.
    pub(crate) aliases: &'static [(&'static str, &'static str)],
}

impl FactSpelling {
    /// The catalog id `word` launches: the harness's own alias, else `word`.
    pub(crate) fn catalog_id(self, word: &str) -> &str {
        self.aliases
            .iter()
            .find(|(alias, _)| *alias == word)
            .map_or(word, |(_, id)| id)
    }
}

/// How a harness whose capability row reads no effort spells one in argv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FactEffort {
    /// A dedicated flag, split or joined.
    Flag(&'static [&'static str]),
    /// The model slug's last `-` part, when it is an effort word.
    SlugSuffix,
    /// The variant request after the model word's `#`, when it is an effort word.
    Variant,
    /// No spelling.
    None,
}

/// How a multi-provider harness names the route in argv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FactRoute {
    /// A dedicated flag, split or joined.
    Flag(&'static [&'static str]),
    /// The model word's first `/` component.
    Namespace,
    /// No spelling.
    None,
}

/// How one drawn model name is judged against the profile's pin.
///
/// Data on the adapter row, next to [`ModelSpec`]: the drift decision matches
/// this value, never the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinMatch {
    /// Byte equality: the drawn name satisfies the pin only when it is the
    /// same string (every tool whose frame draws the flag's own vocabulary).
    Exact,
    /// Family/version equivalence (claude): the frame draws a display label
    /// (`Fable 5.1`) while the flag pins a harness id (`fable`), so the
    /// decision compares tokenised families and versions instead.
    FamilyVersion,
}

/// Which pane grammar proves a live model-and-effort identity for one harness.
///
/// Data only — the identity reader matches this enum, never the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdentitySpec {
    /// The identity row inside a border-delimited composer (Claude's `🧠` row).
    BorderComposer,
    /// The `model effort · path` footer under a style-delimited composer.
    StyleFooter,
    /// The `model · effort · path · mode` footer under the composer's closing
    /// rule.
    RuleFooter,
    /// The `mode · model · effort` status row above a heavy-rail bottom edge.
    RailStatus,
    /// The `model (effort)` text inside a rounded composer's bottom border.
    BorderText,
    /// The trailing `model · effort` label on the last drawn row.
    TrailingLabel,
    /// No grammar is modelled: a pane proves no identity.
    Unmodelled,
}

/// In-place compaction capability: which `/compact`-shaped command ae may
/// drive in this harness, if any (R11). Data only — the call site matches
/// this enum, never the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactSpec {
    /// `<command> <instructions>`: the harness takes guidance with the
    /// command (claude, grok).
    Guided {
        /// The compaction command.
        command: &'static str,
    },
    /// `<command>` alone; the checkpoint carried the guidance (codex, gemini,
    /// muse, opencode).
    Bare {
        /// The compaction command.
        command: &'static str,
    },
    /// No drivable command (agy, unknown).
    Unsupported {
        /// Why no command can be driven.
        reason: &'static str,
    },
}

impl CompactSpec {
    /// What a guided dispatch says between its command and the checkpoint
    /// reference, and after it. ONE owner for the writer and the recognizer.
    const GUIDED_HEAD: &'static str = " checkpoint ";
    const GUIDED_TAIL: &'static str = " saved; compact now, then re-read `";
    const GUIDED_END: &'static str = " brief`";

    /// The installed spelling, also present in transcripts of older builds.
    #[cfg(test)]
    pub(crate) fn guided_dispatch(self, reference: &str) -> Option<String> {
        self.guided_dispatch_for(reference, "ae")
    }

    /// The exact dispatch for this core, or None for a command without guidance.
    pub(crate) fn guided_dispatch_for(self, reference: &str, head: &str) -> Option<String> {
        let Self::Guided { command } = self else {
            return None;
        };
        Some(format!(
            "{command}{}{reference}{}{head}{}",
            Self::GUIDED_HEAD,
            Self::GUIDED_TAIL,
            Self::GUIDED_END
        ))
    }

    /// A transcript can outlive the build that wrote it. Accept only the
    /// exact shell spelling of one absolute path, even for an older core.
    fn dispatch_head(head: &str) -> bool {
        if head == "ae" {
            return true;
        }
        let Ok(words) = crate::words::split(head, &|_| None) else {
            return false;
        };
        matches!(words.as_slice(), [path] if path.starts_with('/')
            && !path.chars().any(char::is_control)
            && crate::words::shell_word(path) == head)
    }

    /// Whether `text` is, byte for byte, the guided dispatch of a request id
    /// seat compaction mints: the `ae` ask prefix and the exact id grammar, never
    /// a review id. The caller hands over the WHOLE untouched text; a trimmed,
    /// extended or reminder-bearing copy is not one.
    #[must_use]
    pub(crate) fn is_guided_dispatch(self, text: &str) -> bool {
        let Self::Guided { command } = self else {
            return false;
        };
        let Some((reference, head)) = text
            .strip_prefix(command)
            .and_then(|rest| rest.strip_prefix(Self::GUIDED_HEAD))
            .and_then(|rest| rest.strip_suffix(Self::GUIDED_END))
            .and_then(|rest| rest.split_once(Self::GUIDED_TAIL))
        else {
            return false;
        };
        let ask = crate::tracked::Kind::Ask.id_prefix();
        crate::tracked::is_request_id(reference)
            && reference
                .strip_prefix(ask)
                .is_some_and(|rest| rest.starts_with('-'))
            && Self::dispatch_head(head)
    }
}

/// How a harness draws a prompt only the HUMAN may answer — data only; the
/// ONE detector that reads it is [`crate::watchdog::human_prompt_class`].
/// MEASURED per tool from a frozen frame: one version's UI text, the same
/// inherited drift hazard as the composer markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptSpec {
    /// Which row asks the question.
    pub(crate) question: Question,
    /// A row the modal draws ABOVE its question, directly under a rule of `─`
    /// as wide as every row of the window. The modal's own anchor where its
    /// question, options and hint are prose a transcript could carry; `None`
    /// asks for none.
    pub(crate) title: Option<&'static str>,
    /// The glyph a SELECTED option row starts with.
    pub(crate) selected: char,
    /// Literals, one of which the KEY-HINT row carries.
    pub(crate) keys: &'static [&'static str],
    /// How far up from the last non-blank row the whole shape must sit, in
    /// ROWS: from the title's rule when there is a title, else the question.
    pub(crate) window: usize,
    /// Whether the key-hint row must be the window's LAST non-blank row: the
    /// anchor of a modal with no ruled title whose tool's composer guard cannot
    /// read a plain capture (codex), so a block quoted above a live composer and
    /// footer is never a prompt.
    pub(crate) hint_last: bool,
    /// The folder-trust block this prompt can be, MEASURED whole; the only
    /// prompt `auto_trust` may answer. `None` answers nothing.
    pub(crate) trust: Option<TrustSpec>,
    /// The same prompt as another version of the tool draws it, read when
    /// this one is not drawn; `None` ends the list.
    pub(crate) also: Option<&'static PromptSpec>,
}

/// Where a trust block draws its folder row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderAt {
    /// Under [`TrustSpec::heading`], directly above the question.
    UnderHeading,
    /// Under the heading, optionally followed by the note and a project root.
    Codex { note: &'static str, window: usize },
    /// The project root and the folder the tool opened, under the question.
    Repository { opened_from: &'static str },
    /// Under the question ([`TrustSpec::heading`]), on one bare row or
    /// several rows with a gutter. The paragraphs follow the folder.
    UnderQuestion,
}

/// A folder-trust modal exactly as measured. Wrapped rows of a
/// paragraph are joined with one space, so the block reads the same at every
/// width; a wrapped folder is no word wrap and has its own rule
/// (`watchdog`'s `wrapped_folder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrustSpec {
    /// The heading above the folder. When the paths follow the question,
    /// the question itself serves as the heading.
    pub(crate) heading: &'static str,
    /// Every paragraph from the question to the options, in order, the
    /// question's own first.
    pub(crate) paragraphs: &'static [&'static str],
    /// The option rows in drawn order, selection glyph stripped.
    pub(crate) options: &'static [&'static str],
    /// The option that trusts the folder.
    pub(crate) yes: &'static str,
    /// The complete key-hint rows measured for this block, trimmed.
    pub(crate) hints: &'static [&'static str],
    /// The most non-blank rows the modal draws below its hint.
    pub(crate) trailer: usize,
    /// The tool and version this block was measured on, as a differing block's
    /// naming quotes it: a constant, never a live read.
    pub(crate) measured: &'static str,
    /// The home-folder variant of the block, where one is measured.
    pub(crate) home: Option<HomeTrust>,
    /// Whether the tool also draws the block COMPACT: the same paragraphs on
    /// the same rows with no blank row between them, one before the options.
    /// Only that whole form counts; a body split in part is no measured block.
    pub(crate) compact: bool,
    /// For [`FolderAt::UnderHeading`], the number of cells to subtract from
    /// the frame width for a wrapped folder. `None` disables that join.
    /// [`FolderAt::UnderQuestion`] measures its own gutter in `folder_below`.
    pub(crate) wrap: Option<usize>,
    /// Where the folder row is drawn.
    pub(crate) folder: FolderAt,
}

/// The block a tool draws when the folder is the user's home folder: one
/// paragraph replaced, and optionally the settings rows a non-default config
/// home adds before the last paragraph. `auto_trust` answers it only under
/// [`crate::autotrust`]'s home rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HomeTrust {
    /// Which of [`TrustSpec::paragraphs`] the home folder replaces.
    pub(crate) at: usize,
    /// That paragraph as the home folder draws it, wrapped rows joined.
    pub(crate) access: &'static str,
    /// The one warning paragraph drawn when the home folder's project settings
    /// declare hooks.
    pub(crate) hooks: &'static str,
    /// The row drawn with it, in the last paragraph's run, above that
    /// paragraph's own row.
    pub(crate) loads: &'static str,
}

/// A measured start dialog that requires the person at the terminal. Its
/// evidence can name a hold but cannot authorize keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StartupDialog {
    pub(crate) kind: crate::watchdog::DialogKind,
    pub(crate) question: &'static str,
    pub(crate) footer: &'static str,
    pub(crate) window: usize,
    pub(crate) evidence: StartupEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupEvidence {
    /// A ruled trust modal with extra project settings warnings.
    TrustWarnings(TrustWarnings),
    /// Two distinct choices identify the setting even if the model name changes.
    Autocompact {
        marker: char,
        choices: &'static [&'static str],
    },
    /// Ordered rows for a login or trust screen. Some screens also require
    /// all the choices in order, with precisely one selected.
    Rows {
        anchors: &'static [&'static str],
        choices: Option<(char, &'static [&'static str])>,
    },
}

/// One settings-warning combination claude drew in one captured frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettingsShape {
    /// The access paragraph is the home-folder one.
    pub(crate) home: bool,
    /// The permissions warning is drawn.
    pub(crate) permissions: bool,
    /// The hooks warning is drawn.
    pub(crate) hooks: bool,
    /// The source row, exactly.
    pub(crate) loads: &'static str,
    /// The rows this combination's compact block draws beyond
    /// [`PromptSpec::window`] in a narrow frame, because its paragraphs wrap
    /// more, as `(frame width, extra rows)`; empty unless measured. A width not
    /// listed draws no extra row.
    pub(crate) narrow: &'static [(usize, usize)],
    /// Whether claude is measured to lose the folder row of this combination's
    /// compact block in a redraw (`tests/fixtures/claude-trust/README.md`).
    pub(crate) folder_row: FolderRow,
}

/// What a redraw does to the folder row of a settings block's compact layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderRow {
    /// Never measured without it: a block with no folder row is refused.
    Drawn,
    /// Measured without it: the heading stands directly above the question.
    /// Such a block names no folder, and `auto_trust` answers it only by the
    /// proof of `TrustSighting::folderless`.
    MayBeLost,
}

/// Claude's settings warnings, measured on 2.1.330.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrustWarnings {
    pub(crate) permissions: &'static str,
    pub(crate) permission_file: &'static str,
    pub(crate) permission_notice: &'static str,
    pub(crate) hooks: &'static str,
    pub(crate) loads: &'static [&'static str],
    /// The settings blocks `auto_trust` answers (owner ruling 2026-11-23,
    /// lead ruling 2026-11-24): exactly the combinations captured as one
    /// frame, whose source row names `.claude/settings.json` alone. A
    /// combination synthesized from separately measured rows is named.
    pub(crate) answers: &'static [SettingsShape],
}

/// An information panel a harness draws in place of its composer until a key
/// closes it — data only, read by [`crate::watchdog::human_prompt_class`]. It
/// is NAMED by its title and hint alone; `auto_trust` may dismiss it only when
/// its body is one listed here WHOLE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PanelSpec {
    /// The title row, trimmed, of a panel that counts nothing.
    pub(crate) title: &'static str,
    /// The title row of a counted panel: these two around `<i> of <n>`.
    pub(crate) counted: (&'static str, &'static str),
    /// The key-hint row, trimmed: the last non-blank row.
    pub(crate) hint: &'static str,
    /// How far up from the hint, in rows, the title must sit, hint included.
    pub(crate) window: usize,
    /// The bodies that may be dismissed, wrapped rows joined; each `{}` is a
    /// slot holding one token with no space or backtick.
    pub(crate) bodies: &'static [&'static str],
    /// The longest a slot may be, in bytes.
    pub(crate) slot_bytes: usize,
}

/// How a human-only prompt's question row is recognised, once trimmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Question {
    /// A row that ENDS with this text: the whole row is the question.
    EndsWith(&'static str),
    /// A row that STARTS with this text: the question runs on past it, so it
    /// is reported through its first `?`.
    StartsWith(&'static str),
}

/// Everything ae needs to know about one agent harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ToolAdapter {
    /// The classifier value that selects this row.
    pub(crate) kind: ToolKind,
    /// Binary classification, metadata, and live process-name spelling.
    pub(crate) name: &'static str,
    /// Live process-name family beyond the exact binary: when `Some`, a live
    /// basename of `prefix` plus a version starting with an ASCII digit also
    /// belongs to this row. Only muse declares one (its launcher `muse`
    /// execs a versioned `muse-bin-<version>`); every other row is `None`
    /// and matches its exact binary only.
    pub(crate) process_family_prefix: Option<&'static str>,
    /// The newest release the frozen fixtures prove for this harness, `None`
    /// where no fixture names one. THE one place a measured release is kept:
    /// `ae list` and `ae doctor` draw a seat's own release beside it, and
    /// `tests/it/toolversion_spec.rs` rebuilds it from the fixture file names.
    /// A fixture of a newer release moves it in the same commit; ae never
    /// judges a seat's release by it (no range, no notice).
    pub(crate) measured_version: Option<&'static str>,
    /// Human-facing name, or the full profile command for an unknown tool.
    pub(crate) label: Option<&'static str>,
    /// The client token a roster row draws beside an observed model, at most
    /// four terminal cells.
    ///
    /// A NAME, not an abbreviation rule: an agent row has room for the model
    /// or for the client spelled out, not both, and the human reading it
    /// already knows their fleet. Short enough that the client never has to
    /// drop out of a narrow row — the model clips instead. Unknown is `-`,
    /// which says ae could not classify the binary rather than naming a tool
    /// it did not see.
    pub(crate) client: &'static str,
    /// Prefix shared by launch-marker writers and tool-store readers.
    pub(crate) launch_marker: Option<&'static str>,
    /// Environment variable that relocates this harness's account/config home.
    pub(crate) config_home_env: Option<&'static str>,
    /// Default config-home directory below `HOME`, for a verified account
    /// variable.
    pub(crate) config_home_default: Option<&'static str>,
    /// Refusal when a client names that default directory explicitly.
    pub(crate) config_home_default_refusal: &'static str,
    /// Fresh-launch and initial-turn behaviour.
    pub(crate) launch: LaunchSpec,
    /// Exact/fallback resume behaviour and its store evidence.
    pub(crate) resume: ResumeSpec,
    /// Whether one conversation can be carried to another account of this same
    /// tool by copying files.
    pub(crate) carry: CarrySpec,
    /// Post-launch conversation-id capture behaviour.
    pub(crate) capture: CaptureSpec,
    /// Input observation and first-turn delivery behaviour.
    pub(crate) input: InputSpec,
    /// The prompt only the human may answer, where one is measured.
    pub(crate) prompt: Option<PromptSpec>,
    /// Start-dialog evidence: logins report a hold; claude's settings-warning
    /// trust block is answered when its source row names `.claude/settings.json`
    /// alone (`TrustWarnings::answers`), and reported otherwise.
    pub(crate) startup: Option<StartupDialog>,
    /// The information panel that can stand where the composer was, where one
    /// is measured.
    pub(crate) panel: Option<PanelSpec>,
    /// Which pane grammar proves this harness's live identity, if any.
    pub(crate) identity: IdentitySpec,
    /// In-place compaction capability (R11).
    pub(crate) compact: CompactSpec,
    /// How ae reads this harness's live model and whether an observation may
    /// be replayed into its model flag on resume.
    ///
    /// The listed spellings are the ones whose resume flag ORDER was measured
    /// (2026-09-13) — claude `--model` and codex `-m`/`--model`. That
    /// measurement proves ae can FIND and REWRITE the flag; it never proves
    /// the text scraped from a live pane is a LEGAL VALUE for it, so replay is
    /// its own capability ([`ModelSpec`]). An unobserved tool is never told a
    /// model by ae and is reported drift-unknown.
    pub(crate) model: ModelSpec,
    /// How a drawn model name is judged against the profile's pin.
    pub(crate) pin_match: PinMatch,
    /// How a profile command spells the reasoning effort, if ae reads it.
    pub(crate) effort: EffortSpec,
    /// Local quota discovery behaviour.
    pub(crate) quota: QuotaSpec,
    /// Local usage discovery behaviour.
    pub(crate) usage: UsageSpec,
    /// How the board reads this harness.
    pub(crate) board: BoardSpec,
}

// Measured in tests/fixtures/dialogseat. The tallest supported Claude frame
// occupies 47 rows including its rule and footer at 34x12.
const CLAUDE_SETTINGS_TRUST: StartupDialog = StartupDialog {
    kind: crate::watchdog::DialogKind::FolderTrust,
    question: "Quick safety check:",
    footer: "Enter to confirm · Esc to cancel",
    window: 52,
    evidence: StartupEvidence::TrustWarnings(TrustWarnings {
        permissions: "⚠ This folder pre-approves ",
        permission_file: "in .claude/settings.json:",
        permission_notice: "These will apply without asking. Only proceed if you trust this configuration.",
        hooks: "⚠ This folder configures hooks that can run commands without asking, declared in .claude/settings.json",
        loads: &[
            "Trusting this folder loads .claude/settings.json.",
            "Trusting this folder loads .claude/settings.json (runs commands).",
            "Trusting this folder loads .claude/settings.json (runs commands) and .mcp.json here or above (MCP servers).",
        ],
        // tests/fixtures/dialogseat/claude-2.1.330-settings-only-120x40.txt,
        // -settings-80x24.txt and -hooks-80x50.txt; the home row is
        // tests/fixtures/claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt.
        answers: &[
            SettingsShape {
                home: false,
                permissions: false,
                hooks: false,
                loads: "Trusting this folder loads .claude/settings.json.",
                narrow: &[],
                folder_row: FolderRow::Drawn,
            },
            SettingsShape {
                home: false,
                permissions: true,
                hooks: false,
                loads: "Trusting this folder loads .claude/settings.json.",
                narrow: &[],
                folder_row: FolderRow::Drawn,
            },
            SettingsShape {
                home: false,
                permissions: true,
                hooks: true,
                loads: "Trusting this folder loads .claude/settings.json (runs commands).",
                narrow: &[],
                folder_row: FolderRow::Drawn,
            },
            SettingsShape {
                home: true,
                permissions: false,
                hooks: true,
                loads: "Trusting this folder loads .claude/settings.json (runs commands).",
                // The compact block with its folder row, rule to hint: 27 rows at 34 to
                // 36 columns, 26 at 37 and 38, 25 at 39
                // (`claude-home-trust-hooks-2.1.337-*.txt`). Below 34 the hint wraps.
                narrow: &[(34, 2), (35, 2), (36, 2), (37, 1), (38, 1)],
                // A redraw in a window one row shorter than claude drew it in loses ONE
                // row at the pane's edge; at 39x23 that is the folder row, so the
                // heading stands directly above the question and the block is one row
                // shorter (`claude-home-trust-hooks-folderless-*`).
                folder_row: FolderRow::MayBeLost,
            },
        ],
    }),
};

// MEASURED on claude 2.1.354 (2026-12-22, 120x40,
// `tests/fixtures/claude-trust/claude-trust-modal-2.1.354-120x40.txt`): a
// full-width rule, the question, the folder on its own row, one paragraph,
// the options with no numbers and `❯` on "No, exit", and a lowercase hint.
// Only that whole block is answered, by the arrow onto "Yes" and then Enter.
const CLAUDE_TRUST_2354: PromptSpec = PromptSpec {
    question: Question::StartsWith("Trust this folder?"),
    title: None,
    selected: '❯',
    keys: &["to confirm · "],
    window: 20,
    hint_last: false,
    also: Some(&CLAUDE_REPO_TRUST),
    trust: Some(TrustSpec {
        heading: "Trust this folder?",
        paragraphs: &["Files here can run code without asking. Learn more"],
        options: &["No, exit", "Yes, I trust this folder"],
        yes: "Yes, I trust this folder",
        hints: &["enter to confirm · esc to cancel"],
        trailer: 0,
        measured: "claude 2.1.354",
        // 2.1.358: two sentences on separate rows of the same run. No
        // settings rows were measured in this layout.
        home: Some(HomeTrust {
            at: 0,
            access: "This is your home folder, so Yes lasts for this session only. \
                     Files here can run code without asking. Learn more",
            hooks: "",
            loads: "",
        }),
        compact: false,
        wrap: None,
        folder: FolderAt::UnderQuestion,
    }),
};

pub(crate) const REPOSITORY_QUESTION: &str = "Trust this repository?";

// 2.1.358 asks about the main checkout even in a subfolder or a linked worktree.
const CLAUDE_REPO_TRUST: PromptSpec = PromptSpec {
    question: Question::StartsWith(REPOSITORY_QUESTION),
    title: None,
    selected: '❯',
    keys: &["to confirm · "],
    window: 20,
    hint_last: false,
    also: None,
    trust: Some(TrustSpec {
        heading: REPOSITORY_QUESTION,
        paragraphs: &["Files here can run code without asking. Learn more"],
        options: &["No, exit", "Yes, I trust this repository"],
        yes: "Yes, I trust this repository",
        hints: &["enter to confirm · esc to cancel"],
        trailer: 0,
        measured: "claude 2.1.358",
        home: None,
        compact: false,
        wrap: None,
        folder: FolderAt::Repository {
            opened_from: "Opened from",
        },
    }),
};

// MEASURED on claude 2.1.330 (2026-11-23): the home-folder block, drawn since
// 2.1.326 for a folder that is the user's HOME. `tests/fixtures/claude-trust/`
// holds it with the default config home (no settings rows, hooks declared or
// not) and with `CLAUDE_CONFIG_DIR` elsewhere, where the home folder's
// `.claude/settings.json` is project settings and draws the hooks rows.
const CLAUDE_HOME_TRUST: HomeTrust = HomeTrust {
    at: 1,
    access: "Claude Code'll be able to read, edit, and execute files here. This is your home \
             folder, so Yes lasts for this session only.",
    hooks: "⚠ This folder configures hooks that can run commands without asking, declared in \
            .claude/settings.json",
    loads: "Trusting this folder loads .claude/settings.json (runs commands).",
};

const CODEX_LOGIN: StartupDialog = StartupDialog {
    kind: crate::watchdog::DialogKind::Login,
    question: "Choose how you want to use Codex.",
    footer: "Press enter to continue",
    window: 24,
    evidence: StartupEvidence::Rows {
        anchors: &[
            "Welcome to Codex, OpenAI's command-line coding agent",
            "Choose how you want to use Codex.",
        ],
        choices: Some((
            '>',
            &[
                "1. Sign in with ChatGPT",
                "2. Sign in with Device Code",
                "3. Sign in another way",
            ],
        )),
    },
};

const AGY_LOGIN_ANCHORS: &[&str] = &[
    "Welcome to the Antigravity CLI. You are currently not signed in.",
    "Select login method:",
];
const AGY_LOGIN: StartupDialog = StartupDialog {
    kind: crate::watchdog::DialogKind::Login,
    question: "Select login method:",
    footer: "↑/↓ Navigate · enter Select",
    window: 16,
    evidence: StartupEvidence::Rows {
        anchors: AGY_LOGIN_ANCHORS,
        choices: Some(('>', &["1. Google OAuth", "2. Use a Google Cloud project"])),
    },
};

const GROK_LOGIN: StartupDialog = StartupDialog {
    kind: crate::watchdog::DialogKind::Login,
    question: "Approve in your browser to finish signing in.",
    footer: "ctrl+q quit",
    window: 32,
    evidence: StartupEvidence::Rows {
        anchors: &[
            "Approve in your browser to finish signing in.",
            "Make sure your browser shows this code.",
            "Waiting for approval…",
        ],
        choices: None,
    },
};

const MUSE_TRUST: StartupDialog = StartupDialog {
    kind: crate::watchdog::DialogKind::FolderTrust,
    question: "Do you trust this workspace?",
    footer: "Use Up/Down or 1/2, then Enter. Esc quits.",
    window: 16,
    evidence: StartupEvidence::Rows {
        anchors: &[
            "Do you trust this workspace?",
            "Trusting allows project-local skills, rules, hooks, and plugin config to load before the model runs.",
            "Only trust this workspace when you trust its contents.",
        ],
        choices: Some(('⟩', &["1 Trust and continue", "2 Quit"])),
    },
};

const CLAUDE: ToolAdapter = ToolAdapter {
    kind: ToolKind::Claude,
    name: "claude",
    process_family_prefix: None,
    measured_version: Some("2.1.358"),
    label: Some("claude code"),
    client: "cc",
    launch_marker: None,
    config_home_env: Some("CLAUDE_CONFIG_DIR"),
    config_home_default: Some(".claude"),
    config_home_default_refusal: "config_home equals Claude's default directory under HOME; this switches the Claude state file; use the default client",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::Flag {
            flag: "--session-id",
            grammar: SessionFlags::Common,
        },
        context: ContextChannel::SystemPromptFlag("--append-system-prompt"),
        command: CommandForm::SanitizedEnvironment,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::Claude,
    },
    resume: ResumeSpec {
        // A gone conversation starts fresh, never `--continue` into
        // another seat's newest.
        form: ResumeForm::ExactOnly { exact: "--resume" },
        probe: StoreProbe::ProjectTranscript,
        keep: KeepSpec::Measured {
            model_flags: &["--model"],
            effort: true,
        },
    },
    carry: CarrySpec::ProjectTranscript,
    capture: CaptureSpec::None,
    input: InputSpec {
        model: InputModel::BorderDelimited,
        paste_chip: PasteChip::Breaks,
        composed: Composed::NONE,
        wait_for_process: true,
        paste_initial_on_resume: false,
    },
    // MEASURED on claude 2.1.281 (2026-09-24, private probe panes, 80x24 and
    // 200x50, bare and bypassPermissions alike) and on 2.1.306 (a 39x23 lead
    // pane): the folder-trust modal in a never-trusted directory
    // (`tests/fixtures/claude-trust/`). A full-width rule, "Accessing
    // workspace:", the path, then a question Ink wraps with its `?` mid-row,
    // and the selection `❯` on "No, exit".
    //
    // The window must hold the RULE, because the title is found under it:
    // rule to hint is 16 rows at 200 columns, 17 at 80, 21 at 39 (all three
    // measured); a greedy wrap to `columns - 1`, which reproduces those three
    // frames exactly, gives 19 at 60, 20 at 45-50, 21 at 39-44, 22 at 34-38,
    // 23 at 33 and 25 at 30-32. 25 is the smallest window that still holds the
    // whole modal at 30 columns; the old 20 cropped the rule below 45.
    // The trust block is answered only from 34 columns up, where the 33-cell
    // hint row still draws on ONE row. At 30-33 columns the prompt is NAMED
    // and never answered. A folder longer than its row is cut two cells short
    // of the frame onto further rows, and a space at a cut is dropped
    // (2.1.332, 2.1.330): it is read joined and answered only while claude
    // provably stands in it, and the further rows must still fit the window.
    // Below 30 columns the modal outgrows the window and is not promised.
    // A pane shorter than the modal scrolls its rule off the visible screen, so
    // the screen capture can miss it where the scrollback capture does not.
    // 2.1.332 draws the block COMPACT when the spaced one does not fit the
    // pane's height (`tests/fixtures/trustcompact/CAPTURES.md`): rule to hint
    // is at most the same 25 rows at 39 columns, home hooks and one permission
    // alike. A compact settings block is answered only inside that window too,
    // widened only where a combination lists `SettingsShape::narrow`.
    prompt: Some(PromptSpec {
        question: Question::StartsWith("Quick safety check:"),
        title: Some("Accessing workspace:"),
        selected: '❯',
        keys: &["to confirm · "],
        window: 25,
        hint_last: false,
        also: Some(&CLAUDE_TRUST_2354),
        trust: Some(TrustSpec {
            heading: "Accessing workspace:",
            paragraphs: &[
                "Quick safety check: Is this a project you created or one you trust? (Like your own \
                 code, a well-known open source project, or work from your team). If not, take a \
                 moment to review what's in this folder first.",
                "Claude Code'll be able to read, edit, and execute files here.",
                "Security guide",
            ],
            options: &["No, exit", "Yes, I trust this folder"],
            yes: "Yes, I trust this folder",
            hints: &["Enter to confirm · Esc to cancel"],
            trailer: 0,
            measured: "claude 2.1.332",
            home: Some(CLAUDE_HOME_TRUST),
            compact: true,
            wrap: Some(2),
            folder: FolderAt::UnderHeading,
        }),
    }),
    startup: Some(CLAUDE_SETTINGS_TRUST),
    panel: None,
    identity: IdentitySpec::BorderComposer,
    model: ModelSpec::ReportOnly(&["--model"]),
    pin_match: PinMatch::FamilyVersion,
    effort: EffortSpec::Flag {
        names: &["--effort"],
        vocabulary: &[
            Level::Low,
            Level::Medium,
            Level::High,
            Level::Xhigh,
            Level::Max,
        ],
        env: Some("CLAUDE_CODE_EFFORT_LEVEL"),
    },
    quota: QuotaSpec {
        source: QuotaSource::ClaudeCache,
        qualifier_is_model: true,
        config_home_env: Some("CLAUDE_CONFIG_DIR"),
        default_home: Some(".claude"),
        unsupported_hint: None,
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::ClaudeTranscripts,
    },
    board: BoardSpec::Stream(BoardStream {
        locator: BoardLocator::ProjectTranscripts,
        parser: BoardParser::Claude,
        replies_leg: None,
        follow: BoardFollow::Tail,
    }),
    compact: CompactSpec::Guided {
        command: "/compact",
    },
};

const CODEX: ToolAdapter = ToolAdapter {
    kind: ToolKind::Codex,
    name: "codex",
    process_family_prefix: None,
    measured_version: Some("0.180.0"),
    label: Some("codex"),
    client: "cx",
    launch_marker: Some("CODEX"),
    config_home_env: Some("CODEX_HOME"),
    config_home_default: Some(".codex"),
    config_home_default_refusal: "config_home equals codex's default directory under HOME; use the default client",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::None,
        context: ContextChannel::DeveloperInstructions,
        command: CommandForm::InlinePrompt,
        initial_turn: InitialTurn::RegisterSessionId,
        slim: SlimSpec::Codex,
    },
    resume: ResumeSpec {
        form: ResumeForm::Subcommand {
            grammar: SessionFlags::Common,
            command: "resume",
            after: &["-c", "--config"],
        },
        probe: StoreProbe::DatedRollouts,
        keep: KeepSpec::Measured {
            model_flags: &["-m", "--model"],
            effort: true,
        },
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::HandshakeRolloutOrTui,
    input: InputSpec {
        model: InputModel::StyleDelimited,
        paste_chip: PasteChip::Scalars,
        composed: Composed::NONE,
        wait_for_process: true,
        paste_initial_on_resume: true,
    },
    // MEASURED on codex 0.167.0 (2026-11-10, private probe panes, 80x24 and
    // 200x50 `codex --yolo`, and a 39x23 ae seat pane): the folder-trust modal
    // in a never-trusted git folder (`tests/fixtures/codex-trust/`). "Folder
    // access", the path, one paragraph whose question ends mid-row, and the
    // selection `›` ALREADY on "1. Trust and continue", so the answer is the
    // Enter alone. No rule frames it, and the composer guard reads codex's live
    // `›` by its BOLD style, which a plain capture does not carry: the anchor
    // is the hint row as the LAST non-blank row, because a live codex always
    // draws its composer and footer below anything a transcript quotes.
    // At the same three sizes 0.180.0 adds `⌃c quit` to the hint alone.
    // Heading to hint is 12 rows at 80 columns, 15 at 50 and 17 at 39; 20 holds
    // the block down to the widths where the folder or the second option wraps,
    // and a wrapped block is named, never answered (30 columns wraps both).
    prompt: Some(PromptSpec {
        question: Question::StartsWith("Trust this folder?"),
        title: None,
        selected: '›',
        keys: &["enter continue"],
        window: 20,
        hint_last: true,
        also: None,
        trust: Some(TrustSpec {
            heading: "Folder access",
            paragraphs: &[
                "Trust this folder? Codex can read, edit, and run files here, subject to your \
                 permission settings. Folder settings can run code automatically, even without \
                 a model request. Continue only if you trust these files. Your trust decision \
                 will be saved.",
            ],
            options: &["1. Trust and continue", "2. Back to Agent Command Center"],
            yes: "1. Trust and continue",
            hints: &[
                "enter continue · esc back",
                "enter continue · esc back · ⌃c quit",
            ],
            trailer: 0,
            measured: "codex 0.180.0",
            home: None,
            compact: false,
            wrap: None,
            folder: FolderAt::Codex {
                note: "Note: You’re in a subdirectory of a Git project. Trusting will apply to the \
                       repository root:",
                window: 21,
            },
        }),
    }),
    // MEASURED on codex 0.163.0 (F2, or a click on its footer warning):
    // `tests/fixtures/codex-warning/`.
    startup: Some(CODEX_LOGIN),
    panel: Some(PanelSpec {
        title: "Warnings",
        counted: ("Warnings · ", " · Startup"),
        hint: "k keep & next · esc dismiss & close · ⌃o copy · ←/→ warning · ↓ scroll",
        window: 12,
        bodies: &[
            "Running without the shared background server: command-line configuration overrides (-c, --enable, --disable, or --search) requires embedded mode.",
            "This session was recorded with model `{}` but is resuming with `{}`. Consider switching back to `{}` as it may affect Codex performance.",
            "No warnings",
        ],
        slot_bytes: 256,
    }),
    identity: IdentitySpec::StyleFooter,
    model: ModelSpec::Replayable(&["-m", "--model"]),
    pin_match: PinMatch::Exact,
    effort: EffortSpec::ConfigPair {
        flags: &["-c", "--config"],
        key: "model_reasoning_effort",
        vocabulary: &Level::ALL,
    },
    quota: QuotaSpec {
        source: QuotaSource::CodexRollouts,
        qualifier_is_model: false,
        config_home_env: Some("CODEX_HOME"),
        default_home: Some(".codex"),
        unsupported_hint: None,
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::CodexRollout,
    },
    board: BoardSpec::Stream(BoardStream {
        locator: BoardLocator::RolloutScan,
        parser: BoardParser::Codex,
        replies_leg: None,
        follow: BoardFollow::Tail,
    }),
    compact: CompactSpec::Bare {
        command: "/compact",
    },
};

const GEMINI: ToolAdapter = ToolAdapter {
    kind: ToolKind::Gemini,
    name: "gemini",
    process_family_prefix: None,
    measured_version: None,
    label: Some("gemini cli"),
    client: "gem",
    launch_marker: Some("GEMINI"),
    config_home_env: None,
    config_home_default: None,
    config_home_default_refusal: "",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::None,
        context: ContextChannel::UserTurn { flag: Some("-i") },
        command: CommandForm::InlinePrompt,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::None,
    },
    resume: ResumeSpec {
        // A pending seat starts fresh, never `--resume latest` into
        // another seat's newest.
        form: ResumeForm::ExactOnly { exact: "--resume" },
        probe: StoreProbe::RecordedId,
        keep: KeepSpec::Unmeasured,
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::ChatHistory,
    input: InputSpec {
        model: InputModel::Unmodelled,
        paste_chip: PasteChip::None,
        composed: Composed::NONE,
        wait_for_process: false,
        paste_initial_on_resume: false,
    },
    prompt: None,
    startup: None,
    panel: None,
    identity: IdentitySpec::Unmodelled,
    model: ModelSpec::Unobserved,
    pin_match: PinMatch::Exact,
    effort: EffortSpec::Unsupported,
    quota: QuotaSpec {
        source: QuotaSource::Unsupported,
        qualifier_is_model: false,
        config_home_env: None,
        default_home: Some(".gemini"),
        unsupported_hint: Some("no verified local quota source"),
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::Unsupported,
    },
    board: BoardSpec::Unsupported {
        reason: "gemini: out of scope",
    },
    compact: CompactSpec::Bare {
        command: "/compress",
    },
};

const AGY: ToolAdapter = ToolAdapter {
    kind: ToolKind::Agy,
    name: "agy",
    process_family_prefix: None,
    measured_version: Some("1.5.14"),
    label: Some("antigravity cli"),
    client: "agy",
    launch_marker: Some("AGY"),
    config_home_env: None,
    config_home_default: None,
    config_home_default_refusal: "",
    launch: LaunchSpec {
        session_flags: SessionFlags::Conversation,
        id: IdStyle::None,
        context: ContextChannel::UserTurn { flag: Some("-i") },
        command: CommandForm::InlinePrompt,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::None,
    },
    resume: ResumeSpec {
        // A gone conversation starts fresh, never `--continue` into
        // another seat's newest.
        form: ResumeForm::StrippedExact {
            grammar: SessionFlags::Conversation,
            exact: "--conversation",
        },
        probe: StoreProbe::ConversationDatabase,
        keep: KeepSpec::Unmeasured,
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::ConversationDatabaseOrLog,
    input: InputSpec {
        model: InputModel::Unmodelled,
        paste_chip: PasteChip::None,
        // MEASURED on agy 1.2.6 (2026-09-18, private probe panes, 80x24 and
        // 200x50): the boot frame is BLANK for ~0.5 s, then a "Signing in..."
        // spinner until ~+3 s, and the composer settles at ~+5 s (the account
        // row gains its plan suffix late). The structural anchor is the
        // rule-fenced `>` prompt row plus the footer row beneath it, owned by
        // `region::composed_ui`; this literal is the affordance that must sit
        // in those rows. The model label (`Gemini 3.8 Flash · high`) is NOT a
        // marker: the folder-trust modal carries it too, with no composer.
        // The prompt row must ALSO be empty: a measured single-line draft
        // (2026-09-18) replaces the footer hint with the model label alone,
        // and a wrapped draft adds continuation rows that break the
        // rule/prompt/rule scan. One version's UI text, same inherited drift
        // hazard as opencode's.
        composed: Composed {
            anchor: ComposerAnchor::RuledPrompt,
            markers: &["? for shortcuts"],
            dialog: DialogSig::NONE,
        },
        wait_for_process: false,
        paste_initial_on_resume: false,
    },
    // agy 1.2.6 and 1.6.7: both trust frames in tests/fixtures/agy-composer/.
    prompt: Some(PromptSpec {
        question: Question::EndsWith("?"),
        title: None,
        selected: '>',
        keys: &[
            "enter Confirm",
            "↑/↓ Navigate",
            "↑/↓ navigate · enter confirm",
        ],
        window: 15,
        hint_last: false,
        also: None,
        trust: Some(TrustSpec {
            heading: "Accessing workspace:",
            paragraphs: &[
                "Do you trust the contents of this project?",
                "Antigravity CLI requires permission to read, edit, and execute files here.",
            ],
            options: &["Yes, I trust this folder", "No, exit"],
            yes: "Yes, I trust this folder",
            hints: &[
                "↑/↓ Navigate · enter Confirm",
                "↑/↓ navigate · enter confirm",
            ],
            trailer: 1,
            measured: "agy 1.2.6 and 1.6.7",
            home: None,
            compact: false,
            wrap: None,
            folder: FolderAt::UnderHeading,
        }),
    }),
    startup: Some(AGY_LOGIN),
    panel: None,
    identity: IdentitySpec::TrailingLabel,
    model: ModelSpec::Unobserved,
    pin_match: PinMatch::Exact,
    effort: EffortSpec::Unsupported,
    quota: QuotaSpec {
        source: QuotaSource::Unsupported,
        qualifier_is_model: false,
        config_home_env: None,
        default_home: Some(".gemini/antigravity-cli"),
        unsupported_hint: Some("run agy -p \"/quota\""),
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::Unsupported,
    },
    board: BoardSpec::Stream(BoardStream {
        locator: BoardLocator::SharedHistoryFile,
        parser: BoardParser::Agy,
        replies_leg: Some(RepliesLeg::AgyBrain),
        follow: BoardFollow::Tail,
    }),
    compact: CompactSpec::Unsupported {
        reason: "agy exposes no compaction command",
    },
};

const GROK: ToolAdapter = ToolAdapter {
    kind: ToolKind::Grok,
    name: "grok",
    process_family_prefix: None,
    measured_version: Some("1.0.122"),
    label: Some("grok build"),
    client: "grok",
    launch_marker: None,
    config_home_env: None,
    config_home_default: None,
    config_home_default_refusal: "",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::Flag {
            flag: "--session-id",
            grammar: SessionFlags::ShortAliases,
        },
        // A positional turn preserves the harness's own system prompt.
        context: ContextChannel::UserTurn { flag: None },
        command: CommandForm::InlinePrompt,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::None,
    },
    resume: ResumeSpec {
        // A pending seat starts fresh, never `--continue` into
        // another seat's newest.
        form: ResumeForm::StrippedExact {
            grammar: SessionFlags::ShortAliases,
            exact: "--resume",
        },
        probe: StoreProbe::RecordedId,
        keep: KeepSpec::Unmeasured,
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::None,
    input: InputSpec {
        model: InputModel::Unmodelled,
        paste_chip: PasteChip::None,
        // MEASURED on grok 1.0.34 (2026-09-18, private probe panes, 80x24 and
        // 200x50): the boot frame is BLANK until ~+1 s and the composer is
        // drawn and stable from ~+2 s. The structural anchor is the rounded
        // `╭`/`│`/`╰╯` box, owned by `region::composed_ui`; this literal is
        // the input affordance that must sit on one of its rail rows. The
        // rail row carrying it must hold nothing else and no other rail row
        // may carry text: a measured draft (2026-09-18) keeps `❯` drawn and
        // fills the input row or adds continuation rail rows, so the marker
        // alone would paste into the human's text. The bottom-edge footer
        // (`Weekly limit left: ...`, model, flags) is NOT a marker: quota
        // text is account state, not layout. The "Help improve Grok" banner
        // coexists WITH the composer; no composer-less banner state was
        // observed. One version's UI text, same inherited drift hazard as
        // opencode's.
        composed: Composed {
            anchor: ComposerAnchor::RoundedBox,
            markers: &["❯"],
            dialog: DialogSig::NONE,
        },
        wait_for_process: false,
        paste_initial_on_resume: false,
    },
    prompt: None,
    startup: Some(GROK_LOGIN),
    panel: None,
    identity: IdentitySpec::BorderText,
    model: ModelSpec::Unobserved,
    pin_match: PinMatch::Exact,
    effort: EffortSpec::Unsupported,
    quota: QuotaSpec {
        source: QuotaSource::GrokLog,
        qualifier_is_model: false,
        config_home_env: None,
        default_home: Some(".grok"),
        unsupported_hint: Some("run /usage in grok"),
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::Unsupported,
    },
    board: BoardSpec::Stream(BoardStream {
        locator: BoardLocator::UpdatesScan,
        parser: BoardParser::Grok,
        replies_leg: None,
        follow: BoardFollow::HoldOpenAssistantTurn,
    }),
    compact: CompactSpec::Guided {
        command: "/compact",
    },
};

const MUSE: ToolAdapter = ToolAdapter {
    kind: ToolKind::Muse,
    name: "muse",
    process_family_prefix: Some("muse-bin-"),
    measured_version: Some("1.4.24"),
    label: Some("muse code"),
    client: "muse",
    launch_marker: Some("MUSE"),
    config_home_env: None,
    config_home_default: None,
    config_home_default_refusal: "",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::None,
        // A positional turn preserves the harness's own system prompt.
        context: ContextChannel::UserTurn { flag: None },
        command: CommandForm::InlinePrompt,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::None,
    },
    resume: ResumeSpec {
        form: ResumeForm::Subcommand {
            grammar: SessionFlags::Common,
            command: "resume",
            // Measured 2026-09-30: muse honors root options on either side.
            after: &[],
        },
        // A token-proven directory basename is the session id. Muse logs do
        // not put that id in their `session.jsonl` file name for a store probe.
        probe: StoreProbe::RecordedId,
        keep: KeepSpec::Unmeasured,
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::MuseDatedSessions,
    input: InputSpec {
        // Modelled as a border-delimited composer: the live prompt is the
        // amber `❯` row, the staged content is the bold
        // `[Pasted Content N chars]` token, and the box is bounded below by a
        // full-width rule. Proven against real captures — stuck, occupied,
        // accepted, idle — in `tests/fixtures/muse-composer/`.
        model: InputModel::BorderDelimited,
        paste_chip: PasteChip::None,
        composed: Composed::NONE,
        wait_for_process: false,
        paste_initial_on_resume: false,
    },
    prompt: None,
    startup: Some(MUSE_TRUST),
    panel: None,
    identity: IdentitySpec::RuleFooter,
    model: ModelSpec::Unobserved,
    pin_match: PinMatch::Exact,
    effort: EffortSpec::Unsupported,
    quota: QuotaSpec {
        source: QuotaSource::Unsupported,
        qualifier_is_model: false,
        config_home_env: None,
        default_home: Some(".config/muse"),
        unsupported_hint: Some("no verified local quota source"),
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::Unsupported,
    },
    board: BoardSpec::Stream(BoardStream {
        locator: BoardLocator::SessionFileScan,
        parser: BoardParser::Muse,
        replies_leg: None,
        follow: BoardFollow::Tail,
    }),
    compact: CompactSpec::Bare {
        command: "/compact",
    },
};

const OPENCODE: ToolAdapter = ToolAdapter {
    kind: ToolKind::OpenCode,
    name: "opencode",
    process_family_prefix: None,
    measured_version: Some("2.6.7"),
    label: Some("opencode"),
    client: "oc",
    launch_marker: None,
    config_home_env: None,
    config_home_default: None,
    config_home_default_refusal: "",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::None,
        context: ContextChannel::ConfigFile,
        command: CommandForm::NoInlinePrompt,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::None,
    },
    resume: ResumeSpec {
        // #56: opencode's list is project-scoped by caller cwd, so `--continue`
        // is never provably the seat's own — an unproven seat starts fresh.
        form: ResumeForm::ExactOnly { exact: "--session" },
        probe: StoreProbe::RecordedId,
        // MEASURED on opencode 2.2.1 (2026-10-29, `.local/oc2/route3-results.txt`):
        // a configured model does not move a resumed session off the model it
        // stored, so a model change never keeps the conversation.
        keep: KeepSpec::Unmeasured,
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::SessionList,
    input: InputSpec {
        model: InputModel::Unmodelled,
        paste_chip: PasteChip::None,
        // MEASURED on opencode 1.18.31 (2026-09-15, ae-dev panes, 80x24;
        // 2026-09-19, private probes, 60x15 to 200x50): the boot frame is
        // BLANK for the first ~2.7 s — stable but not composed — while the
        // composer appears at ~+3.0 s. The structural anchor is the box's own
        // `┃` rails and `╹▀` bottom edge, owned by `region::composed_ui`;
        // this literal is the placeholder PREFIX an empty interior may carry
        // (the suggestion after it rotates per launch, and a seat with
        // history draws no placeholder at all). The row above the edge must
        // also parse as the status grammar — position names it, the grammar
        // proves it. Any dialog of the chrome below (measured: the Commands
        // palette and the Sessions list) steals keystrokes while the box
        // stays drawn and empty — a paste would land in the dialog's Search
        // field — so an open one refuses. The permission prompt is the NAMED
        // residual: unmeasured (a `true` turn ran unprompted under default
        // config), and chrome keying would not cover it (no Search field).
        // Tolerable because composed_ui gates only launch-shaped pastes —
        // launch, spawn, brief_retry, and the launch recheck — all
        // pre-first-turn, while send/ask/review never consult it. Widening:
        // brief_retry fires up to 30 min post-spawn, so a seat that has
        // since taken a turn reads composed where main refused it for the
        // unrelated missing placeholder. All UI text of ONE observed
        // version, an inherited version-drift hazard: a renamed composer
        // REFUSES visibly. The v2.3.2 release-highlights dialog draws no
        // Search row, so the chrome above cannot see it: the heavy-rail
        // anchor's named dialog refuses it and names it.
        composed: Composed {
            anchor: ComposerAnchor::HeavyRail,
            markers: &["Ask anything…"],
            dialog: DialogSig {
                dismiss: "esc",
                body: "Search",
                gap: 3,
            },
        },
        wait_for_process: true,
        paste_initial_on_resume: false,
    },
    prompt: None,
    startup: None,
    panel: None,
    identity: IdentitySpec::RailStatus,
    model: ModelSpec::Unobserved,
    pin_match: PinMatch::Exact,
    effort: EffortSpec::Unsupported,
    quota: QuotaSpec {
        source: QuotaSource::Unsupported,
        qualifier_is_model: false,
        config_home_env: None,
        default_home: Some(".local/share/opencode"),
        unsupported_hint: Some("local stats are cost history, not quota"),
        plan: Some(PlanRoute {
            model_flags: &["--model", "-m"],
            prefix: "opencode-go/",
        }),
    },
    usage: UsageSpec {
        source: UsageSource::Unsupported,
    },
    board: BoardSpec::Export {
        steady: "opencode: read once, not followed",
    },
    compact: CompactSpec::Bare {
        command: "/compact",
    },
};

const UNKNOWN: ToolAdapter = ToolAdapter {
    kind: ToolKind::Unknown,
    name: "unknown",
    process_family_prefix: None,
    measured_version: None,
    label: None,
    client: "-",
    launch_marker: None,
    config_home_env: None,
    config_home_default: None,
    config_home_default_refusal: "",
    launch: LaunchSpec {
        session_flags: SessionFlags::Common,
        id: IdStyle::None,
        context: ContextChannel::None,
        command: CommandForm::InlinePrompt,
        initial_turn: InitialTurn::None,
        slim: SlimSpec::None,
    },
    resume: ResumeSpec {
        form: ResumeForm::None,
        probe: StoreProbe::RecordedId,
        keep: KeepSpec::Unmeasured,
    },
    carry: CarrySpec::NotPortable,
    capture: CaptureSpec::None,
    input: InputSpec {
        model: InputModel::Unmodelled,
        paste_chip: PasteChip::None,
        composed: Composed::NONE,
        wait_for_process: false,
        paste_initial_on_resume: false,
    },
    prompt: None,
    startup: None,
    panel: None,
    identity: IdentitySpec::Unmodelled,
    model: ModelSpec::Unobserved,
    pin_match: PinMatch::Exact,
    effort: EffortSpec::Unsupported,
    quota: QuotaSpec {
        source: QuotaSource::Unsupported,
        qualifier_is_model: false,
        config_home_env: None,
        default_home: None,
        unsupported_hint: Some("no local quota adapter"),
        plan: None,
    },
    usage: UsageSpec {
        source: UsageSource::Unsupported,
    },
    board: BoardSpec::Unsupported {
        reason: "unknown tool: out of scope",
    },
    compact: CompactSpec::Unsupported {
        reason: "unknown tool",
    },
};

const KNOWN: [&ToolAdapter; 7] = [&CLAUDE, &CODEX, &GEMINI, &AGY, &GROK, &MUSE, &OPENCODE];

/// Interactive seat grammars, including models no longer in the live catalog.
pub(crate) fn seat_specs() -> impl Iterator<Item = SeatSpec> {
    KNOWN.into_iter().filter_map(ToolAdapter::seat)
}

/// Every explicit config-home environment variable declared by a known adapter.
///
/// Consumers that must isolate a whole process environment use this instead of
/// carrying a second list beside the adapter rows.
pub fn config_home_envs() -> impl Iterator<Item = &'static str> {
    KNOWN.iter().filter_map(|adapter| adapter.config_home_env)
}

/// Every measured info panel a known adapter row declares.
pub(crate) fn panels() -> impl Iterator<Item = PanelSpec> {
    KNOWN.iter().filter_map(|adapter| adapter.panel)
}

/// Measured folder questions and their whole blocks, including alternate layouts.
pub(crate) fn trust_questions() -> impl Iterator<Item = (Question, TrustSpec)> {
    KNOWN
        .iter()
        .flat_map(|adapter| std::iter::successors(adapter.prompt.as_ref(), |spec| spec.also))
        .filter_map(|spec| Some((spec.question, spec.trust?)))
}

/// Whether `token` is a client token some adapter row declares.
///
/// The picker's roster fact lives in a tmux option anyone with the server can
/// set, so its client field is validated against THIS table rather than by
/// shape. `-` is part of the vocabulary because an unclassifiable binary is a
/// thing ae can honestly report; `UNKNOWN` is not in [`KNOWN`], so it is
/// named beside it.
#[must_use]
pub fn is_client_token(token: &str) -> bool {
    KNOWN.iter().any(|adapter| adapter.client == token) || token == UNKNOWN.client
}

/// Capabilities for a direct seat and its unattended invocation.
pub(crate) struct SeatSpec {
    pub(crate) namespace: &'static str,
    pub(crate) model_prefix: &'static str,
    pub(crate) supports_limits: bool,
    pub(crate) unattended: Unattended,
}

#[derive(Clone, Copy)]
pub(crate) enum Unattended {
    PrintJson {
        permission_modes: &'static [&'static str],
    },
    Exec {
        sandbox_modes: &'static [&'static str],
    },
    Plain {
        slash_commands: bool,
        switches: &'static [&'static str],
        values: &'static [&'static str],
        tail: &'static [&'static str],
    },
}

impl Unattended {
    pub(crate) const fn slash_commands(self) -> bool {
        matches!(
            self,
            Self::PrintJson { .. }
                | Self::Plain {
                    slash_commands: true,
                    ..
                }
        )
    }
}

// The unattended grammar and init's interactive profiles share these spellings.
pub(crate) const PERMISSION_MODE: &str = "--permission-mode";
pub(crate) const BYPASS: &str = "bypassPermissions";
pub(crate) const YOLO: &str = "--yolo";
pub(crate) const APPROVAL: &str = "-a";
pub(crate) const NEVER: &str = "never";

/// The permission overrides in ae's own launch templates, in whole words.
pub(crate) struct Approval {
    pub(crate) name: &'static str,
    pub(crate) effect: &'static str,
    pub(crate) overrides: &'static [&'static [&'static str]],
}

impl ToolAdapter {
    pub(crate) const fn approval(&self) -> Option<Approval> {
        match self.kind {
            ToolKind::Claude => Some(Approval {
                name: "Claude Code",
                effect: "asks before commands and file changes.",
                overrides: &[&[PERMISSION_MODE, BYPASS]],
            }),
            ToolKind::Codex => Some(Approval {
                name: "Codex",
                effect: "works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.",
                overrides: &[&[YOLO], &[APPROVAL, NEVER]],
            }),
            ToolKind::Muse => Some(Approval {
                name: "Muse Code",
                effect: "uses its own prompts.",
                overrides: &[&[YOLO]],
            }),
            _ => None,
        }
    }

    /// Presets can run unattended without admitting their harness to composition.
    pub(crate) fn unattended(&self) -> Option<Unattended> {
        match self.kind {
            ToolKind::Grok => Some(Unattended::Plain {
                slash_commands: true,
                switches: &["--always-approve"],
                values: &[
                    "-m",
                    "--model",
                    "--effort",
                    "--reasoning-effort",
                    "--permission-mode",
                    "--sandbox",
                ],
                tail: &["--output-format", "plain", "-p"],
            }),
            ToolKind::Agy => Some(Unattended::Plain {
                slash_commands: false,
                switches: &["--dangerously-skip-permissions", "--sandbox"],
                values: &["--model", "--effort", "--mode"],
                tail: &[
                    "--no-server",
                    "--disable-slash-commands",
                    "--output-format",
                    "text",
                ],
            }),
            _ => self.seat().map(|row| row.unattended),
        }
    }

    /// A composed seat needs a catalog family and a grammar for direct requests.
    pub(crate) const fn seat(&self) -> Option<SeatSpec> {
        match self.kind {
            ToolKind::Claude => Some(SeatSpec {
                namespace: "anthropic",
                model_prefix: "claude-",
                supports_limits: true,
                unattended: Unattended::PrintJson {
                    permission_modes: &["acceptEdits", "auto", BYPASS, "manual", "dontAsk", "plan"],
                },
            }),
            ToolKind::Codex => Some(SeatSpec {
                namespace: "openai",
                model_prefix: "gpt-",
                supports_limits: false,
                unattended: Unattended::Exec {
                    sandbox_modes: &["read-only", "workspace-write", "danger-full-access"],
                },
            }),
            _ => None,
        }
    }

    /// Whether a stripped live basename belongs to this row: its exact
    /// binary, or its declared versioned family — the prefix plus a version
    /// whose first byte is an ASCII digit, which is what excludes
    /// `muse-binx` while surviving a truncated comm. THE ONE family rule,
    /// read by [`ToolKind::from_known_binary_name`] and by
    /// [`crate::procs::name_matches`]; a row declaring no prefix is
    /// byte-identical to a bare `==`.
    pub(crate) fn process_name_matches(&self, base: &str) -> bool {
        if self.name == base {
            return true;
        }
        self.process_family_prefix.is_some_and(|prefix| {
            base.strip_prefix(prefix)
                .is_some_and(|rest| rest.as_bytes().first().is_some_and(u8::is_ascii_digit))
        })
    }
}

/// The lab whose models a seat serves: the unit the cross-provider review rule
/// counts. Unknown is `None`, never a provider of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    OpenAI,
    Google,
    XAi,
    Meta,
}

impl Provider {
    /// The word a record or a notice names it by.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAI => "OpenAI",
            Self::Google => "Google",
            Self::XAi => "xAI",
            Self::Meta => "Meta",
        }
    }
}

/// How a model name a harness draws on its own pane names the lab behind it, under the harness's
/// native convention. A backend that the harness's own config reroutes is invisible here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrawnLab {
    /// The name is a catalog id, and the catalog must name this lab for it.
    Catalog(Provider),
    /// The name is one of a closed list of labels, all of this lab.
    Label(Provider),
    /// Nothing it draws names a lab.
    None,
}

/// How `ae refresh` reads the frame and the conversation store of a harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshReads {
    /// A mode row under the input box, and a store whose every row names its
    /// conversation, a compaction as a `system` row.
    ModeRow,
    /// A status line under the input box, and a store that names its
    /// conversation in the first row only.
    StatusLine,
    /// Neither is measured, so it is never refreshed.
    None,
}

/// The provider a resolved profile command serves, PROVEN from the command
/// alone, or `None`. A tool whose in-pane model switch can reach another lab
/// (Antigravity, `OpenCode`) proves none; so does an unknown tool, an `env`
/// prefix, a leading assignment other than the tool's own account variable,
/// and a flag that reroutes the tool's backend (codex `--oss`, `--profile`,
/// `-p` or a `model_provider` config pair; muse `--provider` naming another
/// lab). What a tool's own config file reroutes is invisible here.
#[must_use]
pub fn served_provider(command: &str) -> Option<Provider> {
    let parsed = crate::launch_cmd::lex_simple_command(command).ok()?;
    let tool = parsed.tool();
    let own = tool.adapter().config_home_env;
    let foreign = parsed
        .assignments
        .iter()
        .any(|word| word.split_once('=').map(|(name, _)| name) != own);
    if foreign || !parsed.runs_first() {
        return None;
    }
    let words = parsed.operands();
    match tool {
        ToolKind::Claude => Some(Provider::Anthropic),
        ToolKind::Codex => (!codex_reroutes(words)).then_some(Provider::OpenAI),
        ToolKind::Muse => (!muse_reroutes(words)).then_some(Provider::Meta),
        ToolKind::Grok => Some(Provider::XAi),
        ToolKind::Gemini => Some(Provider::Google),
        ToolKind::Agy | ToolKind::OpenCode | ToolKind::Unknown => None,
    }
}

/// Whether codex `words` select a backend other than its own: `--oss`, a
/// profile, or a config override of `model_provider*` or `profile*`. A short
/// option's value may be attached, with or without `=`.
fn codex_reroutes(words: &[String]) -> bool {
    let reroutes = |pair: &str| {
        let key = pair.trim_start();
        key.starts_with("model_provider") || key.starts_with("profile")
    };
    words.iter().enumerate().any(|(at, word)| {
        if word == "-c" || word == "--config" {
            return words.get(at + 1).is_some_and(|value| reroutes(value));
        }
        if word == "--oss" || word == "--profile" || word.starts_with("--profile=") {
            return true;
        }
        if let Some(value) = word.strip_prefix("--config=") {
            return reroutes(value);
        }
        if word.starts_with("--") {
            return false;
        }
        word.starts_with("-p")
            || word
                .strip_prefix("-c")
                .map(|value| value.strip_prefix('=').unwrap_or(value))
                .is_some_and(reroutes)
    })
}

/// Whether muse `words` name a provider other than its own, Meta, which muse
/// spells as the provider's word in lowercase.
fn muse_reroutes(words: &[String]) -> bool {
    let own = Provider::Meta.word().to_ascii_lowercase();
    words.iter().enumerate().any(|(at, word)| {
        let value = if word == "--provider" {
            words.get(at + 1).map(String::as_str)
        } else {
            word.strip_prefix("--provider=")
        };
        word.starts_with("--provider") && value != Some(own.as_str())
    })
}

/// How a release of [`ToolKind::steered`] draws its footer's last row in
/// Persistent mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PersistentFooter {
    /// As in every other mode (codex 0.177.4).
    Plain,
    /// With a cell of its own, which also takes the place of the queue hint
    /// while the box holds text (codex 0.178.0).
    Cell,
}

/// One release whose busy steer was measured whole: the launch pins, the box,
/// the footer, the Enter and the receipt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SteeredRelease {
    pub(crate) release: &'static str,
    pub(crate) footer: PersistentFooter,
}

/// Every release a busy steer is admitted on, and the ONE list of them. A
/// release is added only from a measurement: what it draws after the paste
/// cannot be seen before it, so no range and no start check stands in for one.
pub(crate) const STEERED_RELEASES: [SteeredRelease; 2] = [
    SteeredRelease {
        release: "0.177.4",
        footer: PersistentFooter::Plain,
    },
    SteeredRelease {
        release: "0.178.0",
        footer: PersistentFooter::Cell,
    },
];

/// The measured entry of `release`, `None` for every other one.
pub(crate) fn steered_release(release: &str) -> Option<&'static SteeredRelease> {
    STEERED_RELEASES
        .iter()
        .find(|entry| entry.release == release)
}

impl ToolKind {
    /// Measured on `OpenCode` 2.6.7, Grok Build 1.0.122 and agy 1.6.7.
    pub(crate) const fn turn_dialog(self) -> Option<TurnDialog> {
        match self {
            Self::Agy => Some(TurnDialog::Picker {
                title: "Question",
                prefix: "Question 1/1: ",
                hint: "↑/↓ navigate · enter select · esc skip",
                status: "esc to cancel ",
            }),
            Self::OpenCode => Some(TurnDialog::Heading {
                rail: '┃',
                box_end: "╹▀",
                permission: ["△ Permission required", "△ Reject permission"],
                question: "Questions",
            }),
            Self::Grok => Some(TurnDialog::Footer {
                select: ":select",
                permission: "Tab:permission",
                question: ["Tab:next answer", "Tab:question"],
                save: ["Enter:save", "Esc:cancel"],
                input_edges: ['╰', '│'],
                feedback: "Enter:send",
                answer: "Enter:submit",
                back: "Esc:back",
            }),
            _ => None,
        }
    }

    /// Grok Build 1.0.116, 26 to 200 columns. Only a person may answer.
    pub(crate) const fn clipped_trust(self) -> Option<ClippedTrust> {
        match self {
            Self::Grok => Some(ClippedTrust {
                question: "Do you trust the contents of this directory?",
                shortest: "Do you trust the",
                choices: ["Yes, proceed y", "No, quit n"],
            }),
            _ => None,
        }
    }

    /// Claude Code 2.1.358, 39 to 120 columns. Only a person may consent.
    pub(crate) const fn consents(self) -> &'static [Consent] {
        match self {
            Self::Claude => &[
                Consent {
                    kind: crate::watchdog::DialogKind::BypassPermissions,
                    title: "WARNING: Claude Code running in Bypass Permissions mode",
                    choices: ["No, exit", "Yes, I accept"],
                    selected: '❯',
                    hint: "enter to confirm · esc to cancel",
                },
                Consent {
                    kind: crate::watchdog::DialogKind::ExternalImports,
                    title: "Allow external CLAUDE.md file imports?",
                    choices: [
                        "No, disable external imports",
                        "Yes, allow external imports",
                    ],
                    selected: '❯',
                    hint: "enter to confirm · esc to disable",
                },
            ],
            _ => &[],
        }
    }

    /// A second measured dialog selected by its own footer.
    pub(crate) const fn alternate_startup(self) -> Option<StartupDialog> {
        match self {
            // agy 1.6.7 changed both choices along with the hint.
            Self::Agy => Some(StartupDialog {
                footer: "↑/↓ navigate · enter select",
                evidence: StartupEvidence::Rows {
                    anchors: AGY_LOGIN_ANCHORS,
                    choices: Some(('>', &["1. Continue with Google", "2. Use enterprise SSO"])),
                },
                ..AGY_LOGIN
            }),
            // Claude Code 2.1.358 at 80 columns. Only the owner chooses this setting.
            Self::Claude => Some(StartupDialog {
                kind: crate::watchdog::DialogKind::Autocompact,
                question: "Autocompact now defaults to 400k tokens",
                footer: "enter to confirm · esc to close",
                window: 20,
                evidence: StartupEvidence::Autocompact {
                    marker: '❯',
                    choices: &["Apply (all models)", "Apply (Opus 5.6 only)", "Keep 1M"],
                },
            }),
            _ => None,
        }
    }

    /// Measured on Claude Code 2.1.352, 2.1.357 and 2.1.358. The threshold is
    /// undocumented, so keep recognizing the question even when ae sets it.
    #[must_use]
    pub(crate) const fn resume_question(self) -> Option<ResumeQuestion> {
        match self {
            Self::Claude => Some(ResumeQuestion {
                age_default: ("CLAUDE_CODE_RESUME_THRESHOLD_MINUTES", "99999999"),
                explanation: "Resuming the full session uses a lot of your usage limits. \
                              Resuming from a summary uses less.",
                options: "1. Resume from summary (instant, recommended) \
                          2. Resume full session as-is 3. Don't ask again",
                selected: '❯',
                hint: "enter to confirm · esc to cancel",
            }),
            _ => None,
        }
    }

    /// Classify one known bare binary name, preserving absence as `None`.
    #[must_use]
    pub(crate) fn from_known_binary_name(name: &str) -> Option<Self> {
        KNOWN
            .iter()
            .find(|adapter| adapter.process_name_matches(name))
            .map(|adapter| adapter.kind)
    }

    /// The vendor dialog this tool draws that only a human answers, when
    /// `question` is its question row: how a refusal NAMES it. Matched by the
    /// question line alone (a row may carry a leading marker), because no body
    /// text or footer of these dialogs was measured. ae never answers one.
    #[must_use]
    pub fn human_dialog(self, question: &str) -> Option<&'static str> {
        match self {
            Self::Claude if question.ends_with(CLAUDE_CLOUD_MEMORY_QUESTION) => {
                Some(CLAUDE_CLOUD_MEMORY)
            }
            _ => None,
        }
    }

    /// Classify one bare binary name.
    #[must_use]
    pub fn from_binary_name(name: &str) -> Self {
        Self::from_known_binary_name(name).unwrap_or(Self::Unknown)
    }

    /// Classify a whole profile command, failing toward unknown.
    #[must_use]
    pub fn from_cmd(cmd: &str) -> Self {
        crate::launch_cmd::split_binary(cmd).map_or(Self::Unknown, |split| {
            Self::from_binary_name(split.binary_name())
        })
    }

    /// The one per-client service-tier table: the launch argv words that run
    /// this harness at `tier`, or `None` when ae knows no native switch for
    /// it. A tool that gains a row here gains `--fast`, `--no-fast`, the
    /// `[fast]` section and the `tier.<slot>` row at once; every caller
    /// refuses or leaves dormant a tool without one. For codex 0.174.0 ae
    /// writes the canonical `priority` id (codex also reads `fast` as
    /// priority) or `default`, and codex takes the last `-c` pair of a key.
    #[must_use]
    pub const fn tier_argv(self, tier: crate::meta::Tier) -> Option<&'static str> {
        match (self, tier) {
            (Self::Codex, crate::meta::Tier::Fast) => Some("-c service_tier=priority"),
            (Self::Codex, crate::meta::Tier::Standard) => Some("-c service_tier=default"),
            _ => None,
        }
    }

    /// The tools [`Self::tier_argv`] has a row for, comma-separated, for a
    /// refusal that names where the tier works.
    #[must_use]
    pub fn tier_clients() -> String {
        KNOWN
            .iter()
            .map(|adapter| adapter.kind)
            .filter(|kind| kind.tier_argv(crate::meta::Tier::Fast).is_some())
            .map(Self::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Whether this tool's quota is asked of the tool itself, not read from a file.
    #[must_use]
    pub const fn quota_is_asked(self) -> bool {
        matches!(self, Self::Agy)
    }

    /// Whether one client of this tool serves several upstream providers, each
    /// named by the `provider/` part of its `--model` id. A vendor block of such
    /// a tool is the provider's, so the others stay usable.
    #[must_use]
    pub const fn serves_model_providers(self) -> bool {
        matches!(self, Self::OpenCode)
    }

    /// Whether ae reads and gates this tool's own dictation: Claude Code's
    /// hold-mode voice input, started by the `--settings` voice layer and
    /// read from its footer. Codex CLI 0.172.0 has live voice and no
    /// dictation; no other tool has one ae models.
    #[must_use]
    pub const fn dictates(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// The one tool whose hold-mode dictation ae drives from outside the
    /// terminal: the panel mic keys and reads only this tool's frames.
    #[must_use]
    pub const fn hold_dictation() -> Self {
        Self::Claude
    }

    /// The one tool whose running turn a busy owner ask may steer: its paste
    /// joins the turn, and its rollout proves the receipt (measured on each of
    /// [`STEERED_RELEASES`]).
    #[must_use]
    pub const fn steered() -> Self {
        Self::Codex
    }

    /// The adapter whose local queue accepts proven client identifiers.
    #[must_use]
    pub(crate) const fn queued() -> Self {
        Self::Codex
    }

    /// The client whose local plugin can submit a prompt.
    #[must_use]
    pub(crate) const fn carrier() -> Self {
        Self::Claude
    }

    /// Canonical diagnostic and metadata spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.adapter().name
    }

    /// The adapter-owned grammar for observing this harness's current input frame.
    #[must_use]
    pub(crate) const fn input_model(self) -> InputModel {
        self.adapter().input.model
    }

    /// The client token a roster row draws beside this harness's model.
    #[must_use]
    pub const fn client_token(self) -> &'static str {
        self.adapter().client
    }

    /// The newest release of this harness the frozen fixtures prove, or `None`
    /// when no fixture names one.
    #[must_use]
    pub const fn measured_version(self) -> Option<&'static str> {
        self.adapter().measured_version
    }

    pub(crate) fn theme_picker(self, buf: &str) -> Option<PanelSpec> {
        (self == Self::Claude && buf.contains("To change this later, run /theme")).then_some(
            PanelSpec {
                title: "Choose the text style that looks best with your terminal",
                counted: ("Choose the text style ", ""),
                hint: "↑/↓ to navigate · enter to continue · ctrl+t to disable highlighting",
                window: 19,
                bodies: &[],
                slot_bytes: 0,
            },
        )
    }

    /// The capabilities of this harness.
    #[must_use]
    pub(crate) const fn adapter(self) -> &'static ToolAdapter {
        match self {
            Self::Claude => &CLAUDE,
            Self::Codex => &CODEX,
            Self::Gemini => &GEMINI,
            Self::Agy => &AGY,
            Self::Grok => &GROK,
            Self::Muse => &MUSE,
            Self::OpenCode => &OPENCODE,
            Self::Unknown => &UNKNOWN,
        }
    }

    /// The argv spellings [`crate::profile::facts`] describes for this harness when its
    /// capability row reads no model or effort: the shipped and configured profile rows'
    /// syntax. Facts-only data: nothing launches, drifts or resumes from it, and a harness
    /// whose row reads a model or an effort ([`ModelSpec`], [`EffortSpec`]) keeps that reading.
    #[must_use]
    pub(crate) const fn fact_spelling(self) -> FactSpelling {
        match self {
            Self::Grok => FactSpelling {
                model: &["-m", "--model"],
                effort: FactEffort::Flag(&["--effort"]),
                route: FactRoute::None,
                aliases: &[],
            },
            Self::Muse => FactSpelling {
                model: &["--model"],
                effort: FactEffort::Flag(&["--reasoning-effort"]),
                route: FactRoute::Flag(&["--provider"]),
                aliases: &[],
            },
            Self::Agy => FactSpelling {
                model: &["--model"],
                effort: FactEffort::SlugSuffix,
                route: FactRoute::None,
                aliases: &[],
            },
            Self::OpenCode => FactSpelling {
                model: &["--model", "-m"],
                effort: FactEffort::Variant,
                route: FactRoute::Namespace,
                aliases: &[],
            },
            Self::Claude => FactSpelling {
                model: &[],
                effort: FactEffort::None,
                route: FactRoute::None,
                // Design #257 §4: Claude Code's `fable` alias launches claude-fable-5-1.
                aliases: &[("fable", "claude-fable-5-1")],
            },
            Self::Codex | Self::Gemini | Self::Unknown => FactSpelling {
                model: &[],
                effort: FactEffort::None,
                route: FactRoute::None,
                aliases: &[],
            },
        }
    }

    /// Whether an explicit config home for this tool can be newly broken by a
    /// working-directory change: only the cwd-keyed transcript probe reads
    /// the candidate cwd, so only it can newly fall back after a move. Every
    /// other probe (dated rollouts, record-only ids, HOME-anchored stores)
    /// is provably unaffected by where the work directory spells.
    #[must_use]
    pub(crate) const fn explicit_home_is_cwd_keyed(self) -> bool {
        matches!(self.adapter().resume.probe, StoreProbe::ProjectTranscript)
    }

    /// How a model name this harness draws names a lab: only the two frames ae reads closed
    /// model names from.
    #[must_use]
    pub(crate) const fn drawn_lab(self) -> DrawnLab {
        match self {
            Self::Claude => DrawnLab::Label(Provider::Anthropic),
            Self::Codex => DrawnLab::Catalog(Provider::OpenAI),
            Self::Gemini | Self::Agy | Self::Grok | Self::Muse | Self::OpenCode | Self::Unknown => {
                DrawnLab::None
            }
        }
    }

    /// Whether tmux may read this harness's foreground as its release instead of its name: only
    /// Claude's native install is measured ([`crate::procs::observed_harness`]).
    #[must_use]
    pub(crate) const fn foreground_may_be_version(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// Whether a fresh start of this harness proves which instructions its
    /// conversation holds, and an exact resume keeps that proof
    /// ([`crate::policy`]): only Claude and Codex are measured. The context
    /// channel alone does not show it.
    #[must_use]
    pub(crate) const fn proves_instructions(self) -> bool {
        matches!(self, Self::Claude | Self::Codex)
    }

    /// How `ae refresh` reads this harness ([`crate::refresh_facts`]).
    #[must_use]
    pub(crate) const fn refresh_reads(self) -> RefreshReads {
        match self {
            Self::Claude => RefreshReads::ModeRow,
            Self::Codex => RefreshReads::StatusLine,
            Self::Gemini | Self::Agy | Self::Grok | Self::Muse | Self::OpenCode | Self::Unknown => {
                RefreshReads::None
            }
        }
    }

    /// Whether this tool classified to a known harness (vs the unknown
    /// fallback a bare name falls toward).
    #[must_use]
    pub(crate) const fn is_known(self) -> bool {
        !matches!(self, Self::Unknown)
    }

    /// Whether this tool's seats need generated `opencode.<slot>.md/.json`
    /// context files: only the config-file channel does. The rename's asset
    /// check derives required pairs from the seat tool, never from whatever
    /// files happen to be present.
    #[must_use]
    pub(crate) const fn needs_generated_context(self) -> bool {
        matches!(self.adapter().launch.context, ContextChannel::ConfigFile)
    }

    /// Whether this harness persists multi-line ae turns inside a paste
    /// wrapper: only Claude's store shape is measured (#171). Display-only —
    /// the board's central filter consults it before its wrapper recognizer.
    #[must_use]
    pub(crate) const fn board_has_paste_wrapper(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// Whether `text` is, whole and untouched, the guided compaction dispatch
    /// ae pastes into this harness's seat: its own spec's rendering for an ask
    /// id. The board's reader asks it of a turn's content before any trim.
    #[must_use]
    pub fn is_guided_dispatch(self, text: &str) -> bool {
        self.adapter().compact.is_guided_dispatch(text)
    }

    /// Whether `row` is this harness's row for a usage-limit wait the human
    /// cancelled: only claude 2.1.296's is measured.
    #[must_use]
    pub(crate) fn limit_wait_cancelled(self, row: &str) -> bool {
        matches!(self, Self::Claude)
            && row == "⏺ Automatic continue cancelled · /rate-limit-options to re-arm"
    }

    /// Whether the reseat stop proof judges this harness's limit screen with its
    /// own scan (`watchdog::limit_standing`) instead of the frame grammar: muse,
    /// whose frames the grammar routes to claude's and always reads `Unknown`,
    /// and agy, whose input is unmodelled so the grammar reads no frame at all.
    #[must_use]
    pub(crate) const fn limit_screen_scanned(self) -> bool {
        matches!(self, Self::Agy | Self::Muse)
    }

    /// Whether a plain capture proves this harness's own live composer drawn
    /// (`deliver::region::composer_drawn`, or `clipped` under a long draft), so
    /// the dialog watch reads an unknown frame over it as no dialog: only claude,
    /// measured. Codex's composer needs its style, which a plain capture loses.
    #[must_use]
    pub(crate) const fn plain_composer_proved(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// Whether unknown readings of this harness count toward the dialog watch's
    /// streak: only claude. A codex composer that holds a healthy draft can read
    /// unknown on the plain capture, and no plain reader proves it, so a codex
    /// streak can falsely report a draft held for three cycles (measured, probe
    /// 4). Other harnesses draw no frame a grammar models, or ae scans their
    /// limit screen instead.
    #[must_use]
    pub(crate) const fn unknown_streak_counts(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// Whether ae reads this harness's background task rows under its limit
    /// stop and the vendor's own reset above it (`watchdog::muse_background_tasks`,
    /// `watchdog::muse_limit_reset`), so a refusal names the task and a limit
    /// episode's move may end it on a long limit (#304): only muse, measured.
    #[must_use]
    pub(crate) const fn background_tasks_read(self) -> bool {
        matches!(self, Self::Muse)
    }

    /// Whether its record of its running process names the conversation (`forkid`): measured.
    pub(crate) const fn names_its_conversation(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// Whether a spinner in the pane title measures the turn for filestate.
    pub(crate) const fn titles_its_turn(self) -> bool {
        matches!(self, Self::Grok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one per-client tier table: codex alone has a switch, with the
    /// canonical ids, and every other client refuses both tiers.
    #[test]
    fn only_codex_has_a_service_tier_switch() {
        use crate::meta::Tier;
        assert_eq!(
            ToolKind::Codex.tier_argv(Tier::Fast),
            Some("-c service_tier=priority")
        );
        assert_eq!(
            ToolKind::Codex.tier_argv(Tier::Standard),
            Some("-c service_tier=default")
        );
        for adapter in KNOWN
            .iter()
            .filter(|adapter| adapter.kind != ToolKind::Codex)
        {
            assert_eq!(adapter.kind.tier_argv(Tier::Fast), None, "{}", adapter.name);
            assert_eq!(
                adapter.kind.tier_argv(Tier::Standard),
                None,
                "{}",
                adapter.name
            );
        }
        assert_eq!(ToolKind::Unknown.tier_argv(Tier::Fast), None);
        assert_eq!(ToolKind::tier_clients(), "codex");
    }

    /// A narrow height is measured for the home folder's hooks block alone; any
    /// other combination keeps the one measured height.
    #[test]
    fn only_the_home_hooks_combination_lists_a_narrow_height() {
        let StartupEvidence::TrustWarnings(warnings) = CLAUDE_SETTINGS_TRUST.evidence else {
            panic!("claude's settings dialog is a trust-warnings dialog");
        };
        let listed: Vec<_> = warnings
            .answers
            .iter()
            .filter(|shape| !shape.narrow.is_empty())
            .map(|shape| (shape.home, shape.permissions, shape.hooks))
            .collect();
        assert_eq!(listed, [(true, false, true)]);
    }

    /// A block with no folder row is measured for the home folder's hooks block
    /// alone; every other combination refuses it.
    #[test]
    fn only_the_home_hooks_combination_may_lose_its_folder_row() {
        let StartupEvidence::TrustWarnings(warnings) = CLAUDE_SETTINGS_TRUST.evidence else {
            panic!("claude's settings dialog is a trust-warnings dialog");
        };
        let listed: Vec<_> = warnings
            .answers
            .iter()
            .filter(|shape| shape.folder_row == FolderRow::MayBeLost)
            .map(|shape| (shape.home, shape.permissions, shape.hooks))
            .collect();
        assert_eq!(listed, [(true, false, true)]);
    }

    /// The measured chip forms, each exact: what the count counts, and that
    /// nothing but the one harness's own token matches. Claude writes `+1 line`
    /// and `+2 lines` (2.1.358). The count decides, so either noun may stand
    /// behind any count but none.
    #[test]
    fn a_paste_chip_stands_for_a_payload_of_exactly_its_count() {
        let claude = ToolKind::Claude.adapter().input.paste_chip;
        let codex = ToolKind::Codex.adapter().input.paste_chip;
        for (payload, breaks, scalars) in [
            ("a\nb\nc", 2, 5),
            ("a\nb\nc\n", 3, 6),
            ("a\r\nb\r\nc", 4, 7),
            ("a\rb\nc", 2, 5),
            ("ä⟦😀\n", 1, 4),
        ] {
            for off in [-1, 0, 1] {
                let exact = off == 0;
                for noun in ["line", "lines"] {
                    let drawn = format!("[Pasted text #8 +{} {noun}]", breaks + off);
                    assert_eq!(claude.stands_for(&drawn, payload), exact, "{drawn}");
                    assert!(!codex.stands_for(&drawn, payload), "{drawn}");
                }
                let drawn = format!("[Pasted Content {} chars]", scalars + off);
                assert_eq!(codex.stands_for(&drawn, payload), exact, "{drawn}");
                assert!(!claude.stands_for(&drawn, payload), "{drawn}");
            }
        }
        assert!(claude.stands_for("[Pasted text #12]", "one long line"));
        for drawn in [
            "[Pasted text #12 +0 line]",
            "[Pasted text #12 +0 lines]",
            "[Pasted text #]",
            "[Pasted text #0]",
            "[Pasted text #012]",
            "[Pasted text #1x]",
            "[Pasted text #1",
            "Pasted text #1]",
            "[Pasted text #1] ",
            " [Pasted text #1]",
            "[Pasted text #1 +1 line]",
            "[Pasted text #1 +1 lines]",
        ] {
            assert!(!claude.stands_for(drawn, "one long line"), "{drawn}");
        }
        for drawn in [
            "[Pasted text #1]",
            "[Pasted text #1 +01 line]",
            "[Pasted text #1 +01 lines]",
            "[Pasted text # +1 line]",
            "[Pasted text # +1 lines]",
            "[Pasted text #1 +1]",
            "[Pasted text #1 +1 ]",
            "[Pasted text #1 +1 row]",
            "[Pasted text #1 +1 Line]",
            "[Pasted text #1 +1 liness]",
            "[Pasted text #1 +1 lines line]",
            "[Pasted text #1 +1  line]",
            "[Pasted text #1  +1 line]",
            "[Pasted text #1 +1line]",
            "[Pasted text #1 +1 line ]",
            "[Pasted text #1 1 line]",
            "[Pasted text #1 +1 line",
            "[Pasted text #1 +1 line] ",
            "[Pasted text #1 +1 line][Pasted text #2 +1 line]",
            "[...Truncated text #1 +1 line...]",
            "[...Truncated text #1 +1 lines...]",
        ] {
            assert!(!claude.stands_for(drawn, "a\nb"), "{drawn}");
        }
        for drawn in [
            "[Pasted Content 03 chars]",
            "[Pasted Content 3 chars] #2",
            "[Pasted Content 3 chars",
            "[Pasted Content 3]",
        ] {
            assert!(!codex.stands_for(drawn, "a\nb"), "{drawn}");
        }
        for tool in [ToolKind::Muse, ToolKind::Gemini, ToolKind::Unknown] {
            let chip = tool.adapter().input.paste_chip;
            assert!(!chip.stands_for("[Pasted Content 3 chars]", "a\nb"));
            assert!(!chip.stands_for("[Pasted text #1 +1 line]", "a\nb"));
            assert!(!chip.stands_for("[Pasted text #1 +1 lines]", "a\nb"));
        }
    }

    /// One classifier proves a provider from the command alone, and fails
    /// toward none: a tool that can switch labs in its pane, an unknown tool,
    /// and any word that reroutes a backend prove nothing (#305).
    #[test]
    fn a_command_proves_its_served_provider_only_when_nothing_reroutes_it() {
        use Provider::{Anthropic, Google, Meta, OpenAI, XAi};
        for (command, expected) in [
            ("claude --model claude-opus-5-5", Some(Anthropic)),
            ("CLAUDE_CONFIG_DIR=/a claude --model fable", Some(Anthropic)),
            ("/opt/bin/claude", Some(Anthropic)),
            ("ANTHROPIC_BASE_URL=http://x claude", None),
            ("CODEX_HOME=/a claude", None),
            ("env claude", None),
            (
                "codex --yolo -m gpt-6.1-sol -c model_reasoning_effort=high",
                Some(OpenAI),
            ),
            ("CODEX_HOME=/a codex -m gpt-6-sol", Some(OpenAI)),
            ("codex --oss", None),
            ("codex -p work", None),
            ("codex --profile work", None),
            ("codex --profile=work", None),
            ("codex -c model_provider=ollama", None),
            ("codex --config model_providers.x.name=y", None),
            ("codex -c=model_provider=ollama", None),
            ("codex --config=model_provider=ollama", None),
            ("muse --provider meta --model muse-spark-1.3", Some(Meta)),
            ("muse --model muse-wonder-1.0", Some(Meta)),
            ("muse --provider other --model x", None),
            ("muse --provider=other", None),
            ("muse --provider", None),
            ("grok --always-approve -m grok-4.7", Some(XAi)),
            ("gemini -m gemini-3", Some(Google)),
            ("agy --dangerously-skip-permissions", None),
            ("agy --model gemini-4-argon-high", None),
            ("agy --model claude-opus-5-5", None),
            (
                "opencode --agent build --model openrouter/deepseek/deepseek-v4.1-flash",
                None,
            ),
            ("opencode --model opencode-go/glm-5.3-flash", None),
            ("aider --model gpt-6", None),
            ("claude 'unterminated", None),
            ("", None),
        ] {
            assert_eq!(served_provider(command), expected, "{command}");
        }
        assert_eq!(
            [Anthropic, OpenAI, Google, XAi, Meta].map(Provider::word),
            ["Anthropic", "OpenAI", "Google", "xAI", "Meta"]
        );
    }

    #[test]
    fn an_attached_short_value_or_a_config_profile_reroutes_codex() {
        let proven: Vec<&str> = [
            "codex -pwork",
            "codex -p=work",
            "codex -cmodel_provider=ollama",
            r#"codex -cmodel_provider="ollama""#,
            "codex -c profile=work",
            "codex -cprofile=work",
            "codex --config profile=work",
            "codex --config=profile=work",
        ]
        .into_iter()
        .filter(|command| served_provider(command).is_some())
        .collect();
        assert!(proven.is_empty(), "rerouted yet proven: {proven:?}");
        for command in ["codex -m gpt-6-sol", "codex -c model=gpt-6-sol"] {
            assert_eq!(
                served_provider(command),
                Some(Provider::OpenAI),
                "{command}"
            );
        }
    }

    #[test]
    fn only_agy_and_muse_have_their_limit_screen_judged_by_their_own_scan() {
        let scanned: Vec<&str> = KNOWN
            .iter()
            .filter(|adapter| adapter.kind.limit_screen_scanned())
            .map(|adapter| adapter.name)
            .collect();
        assert_eq!(scanned, ["agy", "muse"]);
        assert!(!ToolKind::Unknown.limit_screen_scanned());
    }

    #[test]
    fn each_adapter_row_carries_a_unique_client_token() {
        let mut seen: Vec<&str> = Vec::new();
        for adapter in KNOWN {
            let token = adapter.kind.client_token();
            assert_eq!(token, adapter.client, "{}: one owner", adapter.name);
            assert!(
                !token.is_empty() && token.len() <= 4,
                "{}: {token:?} must be 1..=4 bytes — the picker's client column",
                adapter.name
            );
            assert!(
                token.bytes().all(|byte| byte.is_ascii_lowercase()),
                "{}: {token:?} must be plain lowercase ASCII — it rides the \
                 roster fact, whose byte set forbids the rest",
                adapter.name
            );
            assert!(
                !seen.contains(&token),
                "{}: {token:?} already names another client",
                adapter.name
            );
            seen.push(token);
            assert!(is_client_token(token), "{}: {token:?}", adapter.name);
        }
        // Unknown is deliberately outside KNOWN and outside that spelling: it
        // says ae could not classify the binary, never that it saw a tool.
        assert_eq!(ToolKind::Unknown.client_token(), "-");
        assert!(is_client_token("-"));
        for absent in ["", "claude", "CC", "cc ", "oc!"] {
            assert!(!is_client_token(absent), "{absent:?}");
        }
    }

    #[test]
    fn each_supported_binary_resolves_to_its_complete_adapter_row() {
        for adapter in KNOWN {
            assert_eq!(ToolKind::from_binary_name(adapter.name), adapter.kind);
            assert_eq!(adapter.kind.adapter(), adapter);
            assert!(adapter.label.is_some());
        }
        assert_eq!(
            ToolKind::from_binary_name("opencode.exe"),
            ToolKind::Unknown
        );
        assert_eq!(ToolKind::from_binary_name("other"), ToolKind::Unknown);
        assert_eq!(ToolKind::Unknown.adapter(), &UNKNOWN);
    }

    #[test]
    fn config_home_envs_are_derived_from_known_adapter_rows() {
        let envs = config_home_envs().collect::<Vec<_>>();
        for expected in ["CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            assert!(envs.contains(&expected), "missing {expected}: {envs:?}");
        }
        assert_eq!(
            envs,
            KNOWN
                .iter()
                .filter_map(|adapter| adapter.config_home_env)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_model_capability_has_three_states_and_claude_is_report_only() {
        // Observe nothing, observe-and-report, observe-and-replay. Claude's
        // footer yields a DISPLAY label, so its observation is reported while
        // its flag is still READ (for the pin and the report) — never rewritten.
        assert_eq!(
            ToolKind::Claude.adapter().model,
            ModelSpec::ReportOnly(&["--model"])
        );
        assert!(ToolKind::Claude.adapter().model.observes());
        assert!(!ToolKind::Claude.adapter().model.replays());
        assert_eq!(ToolKind::Claude.adapter().model.flags(), &["--model"]);

        assert_eq!(
            ToolKind::Codex.adapter().model,
            ModelSpec::Replayable(&["-m", "--model"])
        );
        assert!(ToolKind::Codex.adapter().model.replays());

        for tool in [
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::Muse,
            ToolKind::OpenCode,
            ToolKind::Unknown,
        ] {
            assert_eq!(tool.adapter().model, ModelSpec::Unobserved, "{tool:?}");
            assert!(!tool.adapter().model.observes(), "{tool:?}");
            assert!(!tool.adapter().model.replays(), "{tool:?}");
            assert!(tool.adapter().model.flags().is_empty(), "{tool:?}");
        }
    }

    #[test]
    fn only_claude_judges_a_pin_by_family_version() {
        // Claude's frame draws a display label (`Fable 5.1`) while its flag
        // pins a harness id (`fable`); every other tool draws the flag's own
        // vocabulary, so byte equality is the rule there.
        assert_eq!(
            ToolKind::Claude.adapter().pin_match,
            PinMatch::FamilyVersion
        );
        for tool in [
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::Muse,
            ToolKind::OpenCode,
            ToolKind::Unknown,
        ] {
            assert_eq!(tool.adapter().pin_match, PinMatch::Exact, "{tool:?}");
        }
    }

    #[test]
    fn only_muse_declares_a_versioned_live_process_family() {
        // MEASURED 2026-09-28 (#206): the launcher `muse` execs
        // `muse-bin-<version>`, so the versioned basename classifies muse.
        assert_eq!(
            ToolKind::from_known_binary_name("muse-bin-1.4.0-R4302.1"),
            Some(ToolKind::Muse)
        );
        for near in ["musecode", "muse-binx", "muse-bin-", "muse-binary"] {
            assert_eq!(ToolKind::from_known_binary_name(near), None, "{near:?}");
        }
        assert_eq!(
            ToolKind::Muse.adapter().process_family_prefix,
            Some("muse-bin-")
        );
        for tool in [
            ToolKind::Claude,
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::OpenCode,
            ToolKind::Unknown,
        ] {
            assert_eq!(tool.adapter().process_family_prefix, None, "{tool:?}");
        }
    }

    #[test]
    fn only_the_cwd_keyed_probe_can_break_on_a_directory_move() {
        // The rename's explicit-home preflight shares this owner: adding a
        // cwd-keyed probe to another tool must flip its row here.
        assert!(ToolKind::Claude.explicit_home_is_cwd_keyed());
        for tool in [
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::Muse,
            ToolKind::OpenCode,
            ToolKind::Unknown,
        ] {
            assert!(!tool.explicit_home_is_cwd_keyed(), "{tool:?}");
        }
        for tool in [
            ToolKind::Claude,
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::Muse,
            ToolKind::OpenCode,
        ] {
            assert!(tool.is_known(), "{tool:?}");
        }
        assert!(!ToolKind::Unknown.is_known());
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "seven complete adapter rows are one readable contract matrix"
    )]
    fn capability_rows_pin_the_public_tool_contract() {
        assert_eq!(
            KNOWN.map(|adapter| *adapter),
            [
                ToolAdapter {
                    kind: ToolKind::Claude,
                    name: "claude",
                    process_family_prefix: None,
                    measured_version: Some("2.1.358"),
                    label: Some("claude code"),
                    client: "cc",
                    launch_marker: None,
                    config_home_env: Some("CLAUDE_CONFIG_DIR"),
                    config_home_default: Some(".claude"),
                    config_home_default_refusal: "config_home equals Claude's default directory under HOME; this switches the Claude state file; use the default client",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Common,
                        id: IdStyle::Flag {
                            flag: "--session-id",
                            grammar: SessionFlags::Common,
                        },
                        context: ContextChannel::SystemPromptFlag("--append-system-prompt"),
                        command: CommandForm::SanitizedEnvironment,
                        initial_turn: InitialTurn::None,
                        slim: SlimSpec::Claude,
                    },
                    resume: ResumeSpec {
                        // A gone conversation starts fresh, never
                        // `--continue` into another seat's newest.
                        form: ResumeForm::ExactOnly { exact: "--resume" },
                        probe: StoreProbe::ProjectTranscript,
                        keep: KeepSpec::Measured {
                            model_flags: &["--model"],
                            effort: true
                        },
                    },
                    carry: CarrySpec::ProjectTranscript,
                    capture: CaptureSpec::None,
                    input: InputSpec {
                        model: InputModel::BorderDelimited,
                        paste_chip: PasteChip::Breaks,
                        composed: Composed::NONE,
                        wait_for_process: true,
                        paste_initial_on_resume: false,
                    },
                    prompt: Some(PromptSpec {
                        question: Question::StartsWith("Quick safety check:"),
                        title: Some("Accessing workspace:"),
                        selected: '❯',
                        keys: &["to confirm · "],
                        window: 25,
                        hint_last: false,
                        also: Some(&PromptSpec {
                            question: Question::StartsWith("Trust this folder?"),
                            title: None,
                            selected: '❯',
                            keys: &["to confirm · "],
                            window: 20,
                            hint_last: false,
                            also: Some(&PromptSpec {
                                question: Question::StartsWith("Trust this repository?"),
                                title: None,
                                selected: '❯',
                                keys: &["to confirm · "],
                                window: 20,
                                hint_last: false,
                                also: None,
                                trust: Some(TrustSpec {
                                    heading: "Trust this repository?",
                                    paragraphs: &[
                                        "Files here can run code without asking. Learn more"
                                    ],
                                    options: &["No, exit", "Yes, I trust this repository"],
                                    yes: "Yes, I trust this repository",
                                    hints: &["enter to confirm · esc to cancel"],
                                    trailer: 0,
                                    measured: "claude 2.1.358",
                                    home: None,
                                    compact: false,
                                    wrap: None,
                                    folder: FolderAt::Repository {
                                        opened_from: "Opened from",
                                    },
                                }),
                            }),
                            trust: Some(TrustSpec {
                                heading: "Trust this folder?",
                                paragraphs: &["Files here can run code without asking. \
                                               Learn more"],
                                options: &["No, exit", "Yes, I trust this folder"],
                                yes: "Yes, I trust this folder",
                                hints: &["enter to confirm · esc to cancel"],
                                trailer: 0,
                                measured: "claude 2.1.354",
                                home: Some(HomeTrust {
                                    at: 0,
                                    access: "This is your home folder, so Yes lasts for this session only. \
                                             Files here can run code without asking. Learn more",
                                    hooks: "",
                                    loads: "",
                                }),
                                compact: false,
                                wrap: None,
                                folder: FolderAt::UnderQuestion,
                            }),
                        }),
                        trust: Some(TrustSpec {
                            heading: "Accessing workspace:",
                            paragraphs: &[
                                "Quick safety check: Is this a project you created or one you \
                                 trust? (Like your own code, a well-known open source project, \
                                 or work from your team). If not, take a moment to review \
                                 what's in this folder first.",
                                "Claude Code'll be able to read, edit, and execute files here.",
                                "Security guide",
                            ],
                            options: &["No, exit", "Yes, I trust this folder"],
                            yes: "Yes, I trust this folder",
                            hints: &["Enter to confirm · Esc to cancel"],
                            trailer: 0,
                            measured: "claude 2.1.332",
                            home: Some(HomeTrust {
                                at: 1,
                                access: "Claude Code'll be able to read, edit, and execute files here. \
                                         This is your home folder, so Yes lasts for this session only.",
                                hooks: "⚠ This folder configures hooks that can run commands without \
                                        asking, declared in .claude/settings.json",
                                loads: "Trusting this folder loads .claude/settings.json (runs commands).",
                            }),
                            compact: true,
                            wrap: Some(2),
                            folder: FolderAt::UnderHeading,
                        }),
                    }),
                    startup: Some(CLAUDE_SETTINGS_TRUST),
                    panel: None,
                    identity: IdentitySpec::BorderComposer,
                    model: ModelSpec::ReportOnly(&["--model"]),
                    pin_match: PinMatch::FamilyVersion,
                    effort: EffortSpec::Flag {
                        names: &["--effort"],
                        vocabulary: &[
                            Level::Low,
                            Level::Medium,
                            Level::High,
                            Level::Xhigh,
                            Level::Max
                        ],
                        env: Some("CLAUDE_CODE_EFFORT_LEVEL"),
                    },
                    quota: QuotaSpec {
                        source: QuotaSource::ClaudeCache,
                        qualifier_is_model: true,
                        config_home_env: Some("CLAUDE_CONFIG_DIR"),
                        default_home: Some(".claude"),
                        unsupported_hint: None,
                        plan: None,
                    },
                    usage: UsageSpec {
                        source: UsageSource::ClaudeTranscripts,
                    },
                    board: BoardSpec::Stream(BoardStream {
                        locator: BoardLocator::ProjectTranscripts,
                        parser: BoardParser::Claude,
                        replies_leg: None,
                        follow: BoardFollow::Tail,
                    }),
                    compact: CompactSpec::Guided {
                        command: "/compact"
                    },
                },
                ToolAdapter {
                    kind: ToolKind::Codex,
                    name: "codex",
                    process_family_prefix: None,
                    measured_version: Some("0.180.0"),
                    label: Some("codex"),
                    client: "cx",
                    launch_marker: Some("CODEX"),
                    config_home_env: Some("CODEX_HOME"),
                    config_home_default: Some(".codex"),
                    config_home_default_refusal: "config_home equals codex's default directory under HOME; use the default client",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Common,
                        id: IdStyle::None,
                        context: ContextChannel::DeveloperInstructions,
                        command: CommandForm::InlinePrompt,
                        initial_turn: InitialTurn::RegisterSessionId,
                        slim: SlimSpec::Codex,
                    },
                    resume: ResumeSpec {
                        form: ResumeForm::Subcommand {
                            grammar: SessionFlags::Common,
                            command: "resume",
                            after: &["-c", "--config"],
                        },
                        probe: StoreProbe::DatedRollouts,
                        keep: KeepSpec::Measured {
                            model_flags: &["-m", "--model"],
                            effort: true
                        },
                    },
                    carry: CarrySpec::NotPortable,
                    capture: CaptureSpec::HandshakeRolloutOrTui,
                    input: InputSpec {
                        model: InputModel::StyleDelimited,
                        paste_chip: PasteChip::Scalars,
                        composed: Composed::NONE,
                        wait_for_process: true,
                        paste_initial_on_resume: true,
                    },
                    prompt: Some(PromptSpec {
                        question: Question::StartsWith("Trust this folder?"),
                        title: None,
                        selected: '›',
                        keys: &["enter continue"],
                        window: 20,
                        hint_last: true,
                        also: None,
                        trust: Some(TrustSpec {
                            heading: "Folder access",
                            paragraphs: &[
                                "Trust this folder? Codex can read, edit, and run files here, \
                                 subject to your permission settings. Folder settings can run \
                                 code automatically, even without a model request. Continue \
                                 only if you trust these files. Your trust decision will be \
                                 saved.",
                            ],
                            options: &["1. Trust and continue", "2. Back to Agent Command Center"],
                            yes: "1. Trust and continue",
                            hints: &[
                                "enter continue · esc back",
                                "enter continue · esc back · ⌃c quit",
                            ],
                            trailer: 0,
                            measured: "codex 0.180.0",
                            home: None,
                            compact: false,
                            wrap: None,
                            folder: FolderAt::Codex {
                                note: "Note: You’re in a subdirectory of a Git project. Trusting \
                                       will apply to the repository root:",
                                window: 21,
                            },
                        }),
                    }),
                    startup: Some(CODEX_LOGIN),
                    panel: Some(PanelSpec {
                        title: "Warnings",
                        counted: ("Warnings · ", " · Startup"),
                        hint: "k keep & next · esc dismiss & close · ⌃o copy · ←/→ warning · ↓ scroll",
                        window: 12,
                        bodies: &[
                            "Running without the shared background server: command-line configuration overrides (-c, --enable, --disable, or --search) requires embedded mode.",
                            "This session was recorded with model `{}` but is resuming with `{}`. Consider switching back to `{}` as it may affect Codex performance.",
                            "No warnings",
                        ],
                        slot_bytes: 256,
                    }),
                    identity: IdentitySpec::StyleFooter,
                    model: ModelSpec::Replayable(&["-m", "--model"]),
                    pin_match: PinMatch::Exact,
                    effort: EffortSpec::ConfigPair {
                        flags: &["-c", "--config"],
                        key: "model_reasoning_effort",
                        vocabulary: &Level::ALL,
                    },
                    quota: QuotaSpec {
                        source: QuotaSource::CodexRollouts,
                        qualifier_is_model: false,
                        config_home_env: Some("CODEX_HOME"),
                        default_home: Some(".codex"),
                        unsupported_hint: None,
                        plan: None,
                    },
                    usage: UsageSpec {
                        source: UsageSource::CodexRollout,
                    },
                    board: BoardSpec::Stream(BoardStream {
                        locator: BoardLocator::RolloutScan,
                        parser: BoardParser::Codex,
                        replies_leg: None,
                        follow: BoardFollow::Tail,
                    }),
                    compact: CompactSpec::Bare {
                        command: "/compact"
                    },
                },
                ToolAdapter {
                    kind: ToolKind::Gemini,
                    name: "gemini",
                    process_family_prefix: None,
                    measured_version: None,
                    label: Some("gemini cli"),
                    client: "gem",
                    launch_marker: Some("GEMINI"),
                    config_home_env: None,
                    config_home_default: None,
                    config_home_default_refusal: "",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Common,
                        id: IdStyle::None,
                        context: ContextChannel::UserTurn { flag: Some("-i") },
                        command: CommandForm::InlinePrompt,
                        initial_turn: InitialTurn::None,
                        slim: SlimSpec::None,
                    },
                    resume: ResumeSpec {
                        // A pending seat starts fresh, never
                        // `--resume latest` into another seat's newest.
                        form: ResumeForm::ExactOnly { exact: "--resume" },
                        probe: StoreProbe::RecordedId,
                        keep: KeepSpec::Unmeasured,
                    },
                    carry: CarrySpec::NotPortable,
                    capture: CaptureSpec::ChatHistory,
                    input: InputSpec {
                        model: InputModel::Unmodelled,
                        paste_chip: PasteChip::None,
                        composed: Composed::NONE,
                        wait_for_process: false,
                        paste_initial_on_resume: false,
                    },
                    prompt: None,
                    startup: None,
                    panel: None,
                    identity: IdentitySpec::Unmodelled,
                    model: ModelSpec::Unobserved,
                    pin_match: PinMatch::Exact,
                    effort: EffortSpec::Unsupported,
                    quota: QuotaSpec {
                        source: QuotaSource::Unsupported,
                        qualifier_is_model: false,
                        config_home_env: None,
                        default_home: Some(".gemini"),
                        unsupported_hint: Some("no verified local quota source"),
                        plan: None,
                    },
                    usage: UsageSpec {
                        source: UsageSource::Unsupported,
                    },
                    board: BoardSpec::Unsupported {
                        reason: "gemini: out of scope",
                    },
                    compact: CompactSpec::Bare {
                        command: "/compress"
                    },
                },
                ToolAdapter {
                    kind: ToolKind::Agy,
                    name: "agy",
                    process_family_prefix: None,
                    measured_version: Some("1.5.14"),
                    label: Some("antigravity cli"),
                    client: "agy",
                    launch_marker: Some("AGY"),
                    config_home_env: None,
                    config_home_default: None,
                    config_home_default_refusal: "",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Conversation,
                        id: IdStyle::None,
                        context: ContextChannel::UserTurn { flag: Some("-i") },
                        command: CommandForm::InlinePrompt,
                        initial_turn: InitialTurn::None,
                        slim: SlimSpec::None,
                    },
                    resume: ResumeSpec {
                        form: ResumeForm::StrippedExact {
                            grammar: SessionFlags::Conversation,
                            exact: "--conversation",
                        },
                        probe: StoreProbe::ConversationDatabase,
                        keep: KeepSpec::Unmeasured,
                    },
                    carry: CarrySpec::NotPortable,
                    capture: CaptureSpec::ConversationDatabaseOrLog,
                    input: InputSpec {
                        model: InputModel::Unmodelled,
                        paste_chip: PasteChip::None,
                        composed: Composed {
                            anchor: ComposerAnchor::RuledPrompt,
                            markers: &["? for shortcuts"],
                            dialog: DialogSig::NONE,
                        },
                        wait_for_process: false,
                        paste_initial_on_resume: false,
                    },
                    prompt: Some(PromptSpec {
                        question: Question::EndsWith("?"),
                        title: None,
                        selected: '>',
                        keys: &[
                            "enter Confirm",
                            "↑/↓ Navigate",
                            "↑/↓ navigate · enter confirm"
                        ],
                        window: 15,
                        hint_last: false,
                        also: None,
                        trust: Some(TrustSpec {
                            heading: "Accessing workspace:",
                            paragraphs: &[
                                "Do you trust the contents of this project?",
                                "Antigravity CLI requires permission to read, edit, and \
                                 execute files here.",
                            ],
                            options: &["Yes, I trust this folder", "No, exit"],
                            yes: "Yes, I trust this folder",
                            hints: &[
                                "↑/↓ Navigate · enter Confirm",
                                "↑/↓ navigate · enter confirm"
                            ],
                            trailer: 1,
                            measured: "agy 1.2.6 and 1.6.7",
                            home: None,
                            compact: false,
                            wrap: None,
                            folder: FolderAt::UnderHeading,
                        }),
                    }),
                    startup: Some(AGY_LOGIN),
                    panel: None,
                    identity: IdentitySpec::TrailingLabel,
                    model: ModelSpec::Unobserved,
                    pin_match: PinMatch::Exact,
                    effort: EffortSpec::Unsupported,
                    quota: QuotaSpec {
                        source: QuotaSource::Unsupported,
                        qualifier_is_model: false,
                        config_home_env: None,
                        default_home: Some(".gemini/antigravity-cli"),
                        unsupported_hint: Some("run agy -p \"/quota\""),
                        plan: None,
                    },
                    usage: UsageSpec {
                        source: UsageSource::Unsupported,
                    },
                    board: BoardSpec::Stream(BoardStream {
                        locator: BoardLocator::SharedHistoryFile,
                        parser: BoardParser::Agy,
                        replies_leg: Some(RepliesLeg::AgyBrain),
                        follow: BoardFollow::Tail,
                    }),
                    compact: CompactSpec::Unsupported {
                        reason: "agy exposes no compaction command",
                    },
                },
                ToolAdapter {
                    kind: ToolKind::Grok,
                    name: "grok",
                    process_family_prefix: None,
                    measured_version: Some("1.0.122"),
                    label: Some("grok build"),
                    client: "grok",
                    launch_marker: None,
                    config_home_env: None,
                    config_home_default: None,
                    config_home_default_refusal: "",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Common,
                        id: IdStyle::Flag {
                            flag: "--session-id",
                            grammar: SessionFlags::ShortAliases,
                        },
                        context: ContextChannel::UserTurn { flag: None },
                        command: CommandForm::InlinePrompt,
                        initial_turn: InitialTurn::None,
                        slim: SlimSpec::None,
                    },
                    resume: ResumeSpec {
                        form: ResumeForm::StrippedExact {
                            grammar: SessionFlags::ShortAliases,
                            exact: "--resume",
                        },
                        probe: StoreProbe::RecordedId,
                        keep: KeepSpec::Unmeasured,
                    },
                    carry: CarrySpec::NotPortable,
                    capture: CaptureSpec::None,
                    input: InputSpec {
                        model: InputModel::Unmodelled,
                        paste_chip: PasteChip::None,
                        composed: Composed {
                            anchor: ComposerAnchor::RoundedBox,
                            markers: &["❯"],
                            dialog: DialogSig::NONE,
                        },
                        wait_for_process: false,
                        paste_initial_on_resume: false,
                    },
                    prompt: None,
                    startup: Some(GROK_LOGIN),
                    panel: None,
                    identity: IdentitySpec::BorderText,
                    model: ModelSpec::Unobserved,
                    pin_match: PinMatch::Exact,
                    effort: EffortSpec::Unsupported,
                    quota: QuotaSpec {
                        source: QuotaSource::GrokLog,
                        qualifier_is_model: false,
                        config_home_env: None,
                        default_home: Some(".grok"),
                        unsupported_hint: Some("run /usage in grok"),
                        plan: None,
                    },
                    usage: UsageSpec {
                        source: UsageSource::Unsupported,
                    },
                    board: BoardSpec::Stream(BoardStream {
                        locator: BoardLocator::UpdatesScan,
                        parser: BoardParser::Grok,
                        replies_leg: None,
                        follow: BoardFollow::HoldOpenAssistantTurn,
                    }),
                    compact: CompactSpec::Guided {
                        command: "/compact"
                    },
                },
                ToolAdapter {
                    kind: ToolKind::Muse,
                    name: "muse",
                    process_family_prefix: Some("muse-bin-"),
                    measured_version: Some("1.4.24"),
                    label: Some("muse code"),
                    client: "muse",
                    launch_marker: Some("MUSE"),
                    config_home_env: None,
                    config_home_default: None,
                    config_home_default_refusal: "",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Common,
                        id: IdStyle::None,
                        context: ContextChannel::UserTurn { flag: None },
                        command: CommandForm::InlinePrompt,
                        initial_turn: InitialTurn::None,
                        slim: SlimSpec::None,
                    },
                    resume: ResumeSpec {
                        form: ResumeForm::Subcommand {
                            grammar: SessionFlags::Common,
                            command: "resume",
                            after: &[],
                        },
                        probe: StoreProbe::RecordedId,
                        keep: KeepSpec::Unmeasured,
                    },
                    carry: CarrySpec::NotPortable,
                    capture: CaptureSpec::MuseDatedSessions,
                    input: InputSpec {
                        model: InputModel::BorderDelimited,
                        paste_chip: PasteChip::None,
                        composed: Composed::NONE,
                        wait_for_process: false,
                        paste_initial_on_resume: false,
                    },
                    prompt: None,
                    startup: Some(MUSE_TRUST),
                    panel: None,
                    identity: IdentitySpec::RuleFooter,
                    model: ModelSpec::Unobserved,
                    pin_match: PinMatch::Exact,
                    effort: EffortSpec::Unsupported,
                    quota: QuotaSpec {
                        source: QuotaSource::Unsupported,
                        qualifier_is_model: false,
                        config_home_env: None,
                        default_home: Some(".config/muse"),
                        unsupported_hint: Some("no verified local quota source"),
                        plan: None,
                    },
                    usage: UsageSpec {
                        source: UsageSource::Unsupported,
                    },
                    board: BoardSpec::Stream(BoardStream {
                        locator: BoardLocator::SessionFileScan,
                        parser: BoardParser::Muse,
                        replies_leg: None,
                        follow: BoardFollow::Tail,
                    }),
                    compact: CompactSpec::Bare {
                        command: "/compact"
                    },
                },
                ToolAdapter {
                    kind: ToolKind::OpenCode,
                    name: "opencode",
                    process_family_prefix: None,
                    measured_version: Some("2.6.7"),
                    label: Some("opencode"),
                    client: "oc",
                    launch_marker: None,
                    config_home_env: None,
                    config_home_default: None,
                    config_home_default_refusal: "",
                    launch: LaunchSpec {
                        session_flags: SessionFlags::Common,
                        id: IdStyle::None,
                        context: ContextChannel::ConfigFile,
                        command: CommandForm::NoInlinePrompt,
                        initial_turn: InitialTurn::None,
                        slim: SlimSpec::None,
                    },
                    resume: ResumeSpec {
                        form: ResumeForm::ExactOnly { exact: "--session" },
                        probe: StoreProbe::RecordedId,
                        keep: KeepSpec::Unmeasured,
                    },
                    carry: CarrySpec::NotPortable,
                    capture: CaptureSpec::SessionList,
                    input: InputSpec {
                        model: InputModel::Unmodelled,
                        paste_chip: PasteChip::None,
                        composed: Composed {
                            anchor: ComposerAnchor::HeavyRail,
                            markers: &["Ask anything…"],
                            dialog: DialogSig {
                                dismiss: "esc",
                                body: "Search",
                                gap: 3,
                            },
                        },
                        wait_for_process: true,
                        paste_initial_on_resume: false,
                    },
                    prompt: None,
                    startup: None,
                    panel: None,
                    identity: IdentitySpec::RailStatus,
                    model: ModelSpec::Unobserved,
                    pin_match: PinMatch::Exact,
                    effort: EffortSpec::Unsupported,
                    quota: QuotaSpec {
                        source: QuotaSource::Unsupported,
                        qualifier_is_model: false,
                        config_home_env: None,
                        default_home: Some(".local/share/opencode"),
                        unsupported_hint: Some("local stats are cost history, not quota"),
                        plan: Some(PlanRoute {
                            model_flags: &["--model", "-m"],
                            prefix: "opencode-go/",
                        }),
                    },
                    usage: UsageSpec {
                        source: UsageSource::Unsupported,
                    },
                    board: BoardSpec::Export {
                        steady: "opencode: read once, not followed",
                    },
                    compact: CompactSpec::Bare {
                        command: "/compact"
                    },
                },
            ]
        );
    }

    #[test]
    fn unknown_adapter_is_inert() {
        assert_eq!(
            ToolKind::Unknown.adapter(),
            &ToolAdapter {
                kind: ToolKind::Unknown,
                name: "unknown",
                process_family_prefix: None,
                measured_version: None,
                label: None,
                client: "-",
                launch_marker: None,
                config_home_env: None,
                config_home_default: None,
                config_home_default_refusal: "",
                launch: LaunchSpec {
                    session_flags: SessionFlags::Common,
                    id: IdStyle::None,
                    context: ContextChannel::None,
                    command: CommandForm::InlinePrompt,
                    initial_turn: InitialTurn::None,
                    slim: SlimSpec::None,
                },
                resume: ResumeSpec {
                    form: ResumeForm::None,
                    probe: StoreProbe::RecordedId,
                    keep: KeepSpec::Unmeasured,
                },
                carry: CarrySpec::NotPortable,
                capture: CaptureSpec::None,
                input: InputSpec {
                    model: InputModel::Unmodelled,
                    paste_chip: PasteChip::None,
                    composed: Composed::NONE,
                    wait_for_process: false,
                    paste_initial_on_resume: false,
                },
                prompt: None,
                startup: None,
                panel: None,
                identity: IdentitySpec::Unmodelled,
                model: ModelSpec::Unobserved,
                pin_match: PinMatch::Exact,
                effort: EffortSpec::Unsupported,
                quota: QuotaSpec {
                    source: QuotaSource::Unsupported,
                    qualifier_is_model: false,
                    config_home_env: None,
                    default_home: None,
                    unsupported_hint: Some("no local quota adapter"),
                    plan: None,
                },
                usage: UsageSpec {
                    source: UsageSource::Unsupported,
                },
                board: BoardSpec::Unsupported {
                    reason: "unknown tool: out of scope",
                },
                compact: CompactSpec::Unsupported {
                    reason: "unknown tool",
                },
            }
        );
    }

    #[test]
    fn every_adapter_row_carries_its_compaction_command() {
        // R11 pin: the §2 measured table, one row per adapter. The call site
        // matches `CompactSpec`, never `ToolKind`.
        const GUIDED_COMPACT: CompactSpec = CompactSpec::Guided {
            command: "/compact",
        };
        const BARE_COMPACT: CompactSpec = CompactSpec::Bare {
            command: "/compact",
        };
        const BARE_COMPRESS: CompactSpec = CompactSpec::Bare {
            command: "/compress",
        };
        for (kind, expected) in [
            (ToolKind::Claude, GUIDED_COMPACT),
            (ToolKind::Codex, BARE_COMPACT),
            (ToolKind::Gemini, BARE_COMPRESS),
            (ToolKind::Grok, GUIDED_COMPACT),
            (ToolKind::Muse, BARE_COMPACT),
            (ToolKind::OpenCode, BARE_COMPACT),
        ] {
            assert_eq!(kind.adapter().compact, expected, "{kind:?}");
        }
        for kind in [ToolKind::Agy, ToolKind::Unknown] {
            let spec = kind.adapter().compact;
            assert!(
                matches!(spec, CompactSpec::Unsupported { reason } if !reason.is_empty()),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn the_guided_dispatch_is_recognized_whole_and_only_for_an_ask_id() {
        const ID: &str = "ae-20260923T190939Z-0a5d2b92";
        let claude = ToolKind::Claude.adapter().compact;
        let text = claude.guided_dispatch(ID).expect("a guided spec renders");
        assert_eq!(
            text,
            format!("/compact checkpoint {ID} saved; compact now, then re-read `ae brief`")
        );
        assert!(claude.is_guided_dispatch(&text));
        assert!(ToolKind::Claude.is_guided_dispatch(&text));
        for near in [
            format!("{text} "),
            format!(" {text}"),
            format!("{text}\nmore"),
            format!("x{text}"),
            text.replacen("ae-2026", "review-2026", 1),
            text.replacen("0a5d2b92", "0A5D2B92", 1),
            text.replacen("0a5d2b92", "0a5d2b9", 1),
            text.replacen("Z-", "z-", 1),
            text.replacen("saved;", "saved", 1),
            text.replacen("/compact", "/compress", 1),
            String::new(),
            "/compact".to_owned(),
            "/compact checkpoint  saved; compact now, then re-read `ae brief`".to_owned(),
        ] {
            assert!(!claude.is_guided_dispatch(&near), "{near:?}");
        }
        // A spec that takes no guidance renders none and recognizes none, even
        // on the very text Claude's spec renders.
        for kind in [
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Unknown,
        ] {
            let spec = kind.adapter().compact;
            assert_eq!(spec.guided_dispatch(ID), None, "{kind:?}");
            assert!(!spec.is_guided_dispatch(&text), "{kind:?}");
            assert!(!kind.is_guided_dispatch(&text), "{kind:?}");
        }
    }

    /// A core that is not installed names its full path. The board reads it from another build too,
    /// but only as the one word that ae writes.
    #[test]
    fn a_dispatch_with_the_path_of_a_core_is_recognized_and_a_near_miss_is_not() {
        let told = |ae: &str| {
            format!(
                "/compact checkpoint ae-20260923T190939Z-0a5d2b92 saved; compact now, then re-read `{ae} brief`"
            )
        };
        let missed: Vec<&str> = [
            "/Users/me/ae/target/debug/ae",
            "/opt/builds/ae-core-144",
            "'/Users/me/my builds/ae'",
            r"'/Users/me/it'\''s mine/ae'",
        ]
        .into_iter()
        .filter(|path| !ToolKind::Claude.is_guided_dispatch(&told(path)))
        .collect();
        assert!(missed.is_empty(), "{missed:?}");

        let whole = told("/opt/builds/ae");
        for near in [
            told("builds/ae"),
            told("./ae"),
            told(""),
            told("/opt/my builds/ae"),
            told("'/opt/builds/ae'"),
            told("\"/opt/my builds/ae\""),
            told("'/opt/my builds/ae"),
            told("/opt/builds/ae -x"),
            told("/opt/builds/ae "),
            told(" /opt/builds/ae"),
            told("/opt/builds/ae\n"),
            told("'/opt/my\tbuilds/ae'"),
            format!("{whole} "),
            format!("{whole}\nmore"),
            whole.replacen("ae-2026", "review-2026", 1),
            whole.replacen("`/opt", "/opt", 1),
            whole.replacen(" brief`", " brief --all`", 1),
            whole.replacen(" brief`", " memo`", 1),
        ] {
            assert!(!ToolKind::Claude.is_guided_dispatch(&near), "{near:?}");
        }
        assert!(!ToolKind::Codex.is_guided_dispatch(&whole));
    }
}
