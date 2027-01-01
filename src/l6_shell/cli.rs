//! Argv parsing: the one place that turns a command line into an intent.
//!
//! Deliberately hand-rolled. A CLI argument parser is a dependency this crate
//! does not need — no dependency exists until a measured need does.

use std::path::{Path, PathBuf};

use crate::filters::{ListArgs, UnknownFlag};
use crate::requests::Mode;

/// The subcommand that carries the `requests` helper surface.
pub const REQUESTS: &str = "_requests";

/// The subcommand that carries the `events-tail` helper surface.
pub const EVENTS_TAIL: &str = "_events-tail";

/// `ae archive preview`'s successor: `_archive-preview <session-dir>`.
pub const ARCHIVE_PREVIEW: &str = "_archive-preview";

/// `ae end`'s archive publisher: `_archive-publish <session-dir> <push-outcome>
/// <push-ref> <preserved> <workdir> <archived-at>`.
pub const ARCHIVE_PUBLISH: &str = "_archive-publish";

/// `--from`'s read-only preflight: `_archive-from-preflight <archive-root>
/// <raw-uuid>`.
pub const ARCHIVE_FROM_PREFLIGHT: &str = "_archive-from-preflight";

/// `--purge-history`'s archive deletion: `_archive-purge <session-dir> <aid>
/// <source-session> <parent-id>`.
pub const ARCHIVE_PURGE: &str = "_archive-purge";

/// Local-mode canonical session-state removal: `_end-local-teardown
/// <session-dir>`.
pub const END_LOCAL_TEARDOWN: &str = "_end-local-teardown";

/// Nonlocal canonical + workdir teardown: `_end-nonlocal-teardown <session-dir>
/// [--preserve]`.
pub const END_NONLOCAL_TEARDOWN: &str = "_end-nonlocal-teardown";

/// compact's freeze/resolve step: `_compact-freeze <session-dir>
/// [--keep-history]`.
pub const COMPACT_FREEZE: &str = "_compact-freeze";

/// compact's authorization gate: `_compact-revalidate <dir> <tuple> [--when
/// <label>] [--keep-history]`.
pub const COMPACT_REVALIDATE: &str = "_compact-revalidate";

/// The gate label when the driver passes no `--when` — the single-gate wording the entry had
/// before the two crossings were distinguished, kept so a caller that omits the flag is not
/// silently mislabelled.
pub const DEFAULT_REVALIDATE_WHEN: &str = "before the handover";

/// compact's destructive stage 1: `_compact-archive <dir> <tuple> <archived-at>
/// <push-outcome> <push-ref> <preserved> <workdir> [--keep-history]`.
pub const COMPACT_ARCHIVE: &str = "_compact-archive";

/// compact's destructive stage 2: `_compact-teardown <dir> <tuple>
/// [--keep-history]`.
pub const COMPACT_TEARDOWN: &str = "_compact-teardown";

/// compact's semantic-handover wait: `_compact-wait <dir> <ref> [--timeout
/// <secs>]`.
pub const COMPACT_WAIT: &str = "_compact-wait";

/// compact's `--digest-only` withdrawal: `_compact-cancel <dir> <ref>`.
pub const COMPACT_CANCEL: &str = "_compact-cancel";

/// compact's pre-delivery memo boundary: `_compact-memo-baseline <dir>`.
pub const COMPACT_MEMO_BASELINE: &str = "_compact-memo-baseline";

/// compact's retry-reuse lookup: `_compact-find-outstanding <dir>`.
pub const COMPACT_FIND_OUTSTANDING: &str = "_compact-find-outstanding";

/// The `state` helper's surface — `_state <meta-dir> [<value> [reason…]]`.
pub const STATE: &str = "_state";

/// The `goal` helper's surface — `_goal <meta-dir> [<text…>|--clear|--help]`.
pub const GOAL: &str = "_goal";

/// The `desk` helper's surface — `_desk <meta-dir> [show|set [<file>|-]]`.
pub const DESK: &str = "_desk";

/// The `memo` helper's surface —
/// `_memo <meta-dir> [add [--topic <t>] <text…>|read [--all] [--topic <t>]|list|show <topic>|tail [n]]`.
pub const MEMO: &str = "_memo";

/// The `ask` helper's surface — `_ask <meta-dir> [--cross-session] <target>
/// <question…>`.
pub const ASK: &str = "_ask";

/// The `review` helper's surface — `_review <meta-dir> [--cross-session]
/// <target> <request…>`.
pub const REVIEW: &str = "_review";

/// The `reply` helper's surface — `_reply <meta-dir> [--as <agent>] <request-id> <message…>`.
pub const REPLY: &str = "_reply";

/// The `withdraw` helper's surface — `_withdraw <meta-dir> <request-id> <reason…>`.
pub const WITHDRAW: &str = "_withdraw";

/// The `accept` helper's surface — `_accept <meta-dir> <request-id> <note…>`.
pub const ACCEPT: &str = "_accept";

/// The `send` helper's surface — `_send <meta-dir> [--cross-session] <target>
/// <message…>`.
pub const SEND: &str = "_send";

/// The orchestrator's privileged bare-text surface —
/// `_relay <meta-dir> <session[:agent]> <flags…>`.
pub const RELAY: &str = "_relay";

/// The `interrupt` helper's surface —
/// `_interrupt <meta-dir> [--cross-session] <target> [message…]`.
pub const INTERRUPT: &str = "_interrupt";

/// The `resubmit` helper's surface —
/// `_resubmit <meta-dir> [--cross-session] <target>`.
pub const RESUBMIT: &str = "_resubmit";

/// The watchdog daemon's surface — `_watchdog-run <meta-dir> [knob flags]`.
pub const WATCHDOG_RUN: &str = "_watchdog-run";

/// The telegram bridge daemon's surface —
/// `_telegram-run <ae-home> [--config <p>] [--home <p>] [knob flags]`.
pub const TELEGRAM_RUN: &str = "_telegram-run";

/// The watchdog daemon's LIFECYCLE: `_watchdog <start|stop|status> [session]
/// [--pane <id>]`. The body is [`WATCHDOG_RUN`]; this starts and stops it.
pub const WATCHDOG: &str = "_watchdog";

/// The telegram bridge's LIFECYCLE: `_telegram <start|stop|status> [--config
/// <f>] [--home <d>]`. The body is [`TELEGRAM_RUN`]; this starts and stops it.
pub const TELEGRAM: &str = "_telegram";

/// The Teams bridge daemon's surface — `_teams-run <ae-home> [--config <p>]
/// [--home <p>] [--server-kind <k> --server <v>] --stamp <uuid>`.
pub const TEAMS_RUN: &str = crate::teams_lifecycle::RUN_COMMAND;

/// The Teams bridge's LIFECYCLE: `_teams <start|stop|status> [--config <f>]
/// [--home <d>]`. The body is [`TEAMS_RUN`]; this starts and stops it.
pub const TEAMS: &str = "_teams";

/// `_spawn <meta-dir> <name>` takes `--using <profile>` or both `--role` and `--size`.
/// Automatic review also requires `--for AGENT`.
pub const SPAWN: &str = "_spawn";

/// The retire operation: `_retire <meta-dir> <name|%pane>`.
pub const RETIRE: &str = "_retire";

/// The seat relaunch: `_relaunch <meta-dir> <agent>`.
pub const RELAUNCH: &str = "_relaunch";

/// The whole `end` operation: `_end [-f] [--purge-history|--keep-history]
/// [--assume-stopped] <session-name|all>`.
pub const END: &str = "_end";

/// The whole `stop` operation: `_stop <session-name|all> [-y]`.
pub const STOP: &str = "_stop";

/// The session context menu's own chain: `_session-menu <confirm|apply> …`.
/// Internal — a status binding runs it, never a helper and never a human.
pub const SESSION_MENU: &str = "_session-menu";

/// The console window toggle and lead jump: `_console [--jump] [--client <name>]`.
/// Internal — the server-global `prefix h` and `prefix H` bindings run it.
pub const CONSOLE_TOGGLE: &str = "_console";

/// The orchestrator jump and return: `_orchestrator-jump --client <name>
/// --client-pid <pid> --server-pid <pid> --server-start <t> --from <$s> <@w> <%p>`.
/// Internal — the server-global `prefix O` binding runs it.
pub const ORCHESTRATOR_JUMP: &str = "_orchestrator-jump";

/// The pane reader toggle: `_reader [--client <name>]`. Internal — the
/// server-global `prefix v` binding runs it, and a shell inside a pane may run
/// it with `$TMUX_PANE` instead of a client.
pub const READER: &str = "_reader";

/// The whole `compact` operation: `_compact [-f] [--keep-history]
/// [--digest-only] <session-name> [--exec-plan <path>]`.
pub const COMPACT: &str = "_compact";

/// The identity v2 launch resolver: `_launch-plan [--global <f>] [--local <f>]
/// [--main <name>] [--workers <a,b>]`.
pub const LAUNCH_PLAN: &str = "_launch-plan";

/// The identity v2 first-meta publisher: `_meta-init <dir> --base <file>
/// [--replace]`.
pub const META_INIT: &str = "_meta-init";

/// The identity v2 roster surface: `_roster <dir> <add-seat|remove-seat|
/// set-harness-session|migrate|list> …`.
pub const ROSTER: &str = "_roster";

/// The `workspace.md` render: `_manifest-render <dir> <session> <work-dir>
/// <origin> <mode> <main-pane> [--global <f>] [--local <f>] [--out <path>]`.
pub const MANIFEST_RENDER: &str = "_manifest-render";

/// The per-seat system-prompt render: `_context <dir> <session> <work-dir>
/// <slot> [--global <f>] [--local <f>]`.
pub const CONTEXT: &str = "_context";

/// The orchestrator's sweep: `_monitor sweep <session-dir> [flags]`. The
/// directory must be the CALLER'S OWN session — refused unless `$TMUX_PANE`
/// names a pane of it.
pub const MONITOR: &str = "_monitor";

/// The musl DNS/NSS instrument — `_net-probe <host> [--port <n>]`.
pub const NET_PROBE: &str = "_net-probe";

/// The `say` helper's surface: `_say <dir> [text…]` — the free-text line the
/// Telegram bridge forwards, as a `chat` event.
pub const SAY: &str = "_say";

/// The `peek` helper's surface: `_peek <dir> <target> [lines]`.
pub const PEEK: &str = "_peek";

/// The `agents` helper's surface: `_agents <dir> [--all]`.
pub const AGENTS: &str = "_agents";

/// The read-only quota helper surface: `_quota <dir>`.
pub const QUOTA: &str = "_quota";

/// The read-only usage helper surface: `_usage <dir>`.
pub const USAGE: &str = "_usage";

/// The `focus` helper's surface: `_focus <dir> <target>`.
pub const FOCUS: &str = "_focus";

/// The whole session launch and resume: `_launch --home <ae-home> --cwd <dir>
/// [--global <f>] [--local-config <f>] [--server-kind <k>] [--server <v>]
/// [--attach|--no-attach] [--inside-tmux] -- <user argv…>`.
pub const LAUNCH: &str = "_launch";

/// The detached post-launch capture: `_capture-sid <dir> <slot> <pane>`.
pub const CAPTURE_SID: &str = "_capture-sid";

/// Codex's own session-id handshake: `_register-sid <meta-dir> <slot>
/// [<session-id>]`.
pub const REGISTER_SID: &str = "_register-sid";

/// The environment report: `doctor [--refresh [all|<session>]]`.
pub const DOCTOR: &str = "doctor";

/// First-run harness discovery and global config proposal.
pub const INIT: &str = "init";

/// The rename: `rename [old] <new>`.
pub const RENAME: &str = "rename";

/// `ae reseat <session> <agent> --using <profile[@client]> [--stop-unknown]` — move ONE seat to another
/// profile in place. Validated by [`crate::reseat`].
pub const RESEAT: &str = "reseat";

/// `ae refresh <session> [agent] [--expect-uuid <uuid>]`: give one seat its
/// current instructions and keep its conversation. Validated by
/// `crate::refresh`.
pub const REFRESH: &str = "refresh";

/// The watchdog's own leg that moves a seat stuck on its usage limit:
/// `_auto-reseat <dir> <slot> <key>`. Validated by [`crate::autoreseat`].
pub const AUTO_RESEAT: &str = "_auto-reseat";

/// The watchdog's own leg that runs the orchestrator seat's queued reseat:
/// `_self-reseat <dir> main <id>`. Validated by [`crate::reseat::request`].
pub const SELF_RESEAT: &str = crate::session_launch::capture::SELF_RESEAT;

/// The watchdog's own leg that restarts a lead-pair seat at another effort:
/// `_auto-effort <dir> <slot> <episode>`. Validated by [`crate::effort`].
pub const AUTO_EFFORT: &str = "_auto-effort";

/// The launch prelude's hard-dependency gate: `_check-deps [--bash-major <n>]`.
pub const CHECK_DEPS: &str = "_check-deps";

/// The pane's own command: `_run [--print] [--command-snapshot <cmd>] <session-dir> <slot>`.
pub const RUN: &str = "_run";

/// The session helper set, republished: `_shims-render <session-dir>`.
pub const SHIMS_RENDER: &str = "_shims-render";

/// The publication half of the installer: `_install --from <bundle-dir>`.
pub const INSTALL: &str = "_install";

/// The detached installed-only automatic release check.
pub const AUTOUPGRADE: &str = "_autoupgrade";

/// The detached leg of one step a watchdog decided for the orchestrator.
pub const ORCHESTRATOR_IDLE: &str = crate::session_launch::capture::ORCHESTRATOR_IDLE;

/// A statusline's pipe into ae: `_quota-feed`, the payload on stdin. Answered
/// above the gate's refusal text by [`crate::run`], silent on every path.
pub const QUOTA_FEED: &str = "_quota-feed";

/// What an argv asks the binary to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Print the version line.
    Version,
    /// Print usage.
    Help,
    /// `list` (or its `ls` spelling) with the filters its flags selected.
    List(ListArgs),
    /// Read-only archive index; never reads the live tmux world.
    ListEnded,
    /// `next` (or its `jump` spelling) — the attention navigator.
    Next {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `orchestrator` with the flags its tail named.
    Orchestrator {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_console [--jump] [--client <name>]` — the console toggle and jump, as typed.
    ConsoleToggle {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_orchestrator-jump …` — the `prefix O` jump and return, as typed.
    OrchestratorJump {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_reader [--client <name>]` — the pane reader toggle, as typed.
    Reader {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_say <meta-dir> [text…]` — the `say` helper surface.
    Say {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// The text, as typed.
        tail: Vec<String>,
    },
    /// `_peek <meta-dir> <target> [lines]` — the `peek` helper surface.
    Peek {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// The target and its optional line count.
        tail: Vec<String>,
    },
    /// `_agents <meta-dir> [--all]` — the `agents` helper surface.
    Agents {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// `--all`, or nothing.
        tail: Vec<String>,
    },
    /// `_focus <meta-dir> <target>` — the `focus` helper surface.
    Focus {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// The target.
        tail: Vec<String>,
    },
    /// `_capture-sid <dir> <slot> <pane>` — the detached capture child.
    CaptureSid {
        /// The session meta directory.
        dir: PathBuf,
        /// The seat whose id is being captured.
        slot: String,
        /// Its pane, for the TUI fallback.
        pane: String,
    },
    /// `_register-sid <dir> <slot> [<id>]` — codex's self-registration.
    RegisterSid {
        /// The session meta directory the shim derives from `$0`.
        dir: PathBuf,
        /// The seat registering an id.
        slot: String,
        /// The id the agent named, or `None` to let the core scan for it.
        id: Option<String>,
    },
    /// `_launch …` — a whole session, created or resumed.
    Launch {
        /// Everything after the subcommand, as given.
        tail: Vec<String>,
    },
    /// `_watchdog <start|stop|status> [session] [--pane <id>]` — validated by
    /// [`crate::watchdog_lifecycle::run`].
    Watchdog {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_telegram <start|stop|status> [--config <f>] [--home <d>]` — validated
    /// by [`crate::telegram_lifecycle::run`].
    Telegram {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_teams <start|stop|status> [--config <f>] [--home <d>]` — validated by
    /// [`crate::teams_lifecycle::run`].
    Teams {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_teams-run <ae-home> [flags] --stamp <uuid>` — validated and run by
    /// [`crate::teams_lifecycle::daemon`].
    TeamsRun {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_requests <meta-dir> [mine|inbox|all] [--limit N]` — the helper surface.
    Requests {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// The mode, defaulting to `mine`.
        mode: Mode,
        /// The caller's `--limit`: `None` is the default, `Some(0)` every row.
        limit: Option<usize>,
    },
    /// `_requests <meta-dir> --verify <request-id>` — whether the request, as
    /// this session holds it, carries the human's own words.
    RequestsVerify {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// The request id, as typed.
        id: String,
    },
    /// `_requests <meta-dir> --show <request-id>` — the stored request
    /// and the reply shown in the table.
    RequestsShow {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
        /// The request id, as typed.
        id: String,
    },
    /// `_events-tail <meta-dir>` — the `events-tail` helper surface.
    State {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_goal <meta-dir> [<text…>|--clear|--help]` — validated by
    /// [`crate::goal::parse`].
    Goal {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_desk <meta-dir> [show|set [<file>|-]]` — validated by
    /// [`crate::deskcmd`].
    Desk {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_memo <meta-dir> [add …|read [--all] [--topic <t>]|list|show <topic>|tail [n]]` — validated by
    /// [`crate::memo::parse`].
    Memo {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_ask <meta-dir> <target> <question…>` — validated by
    /// [`crate::tracked::parse`].
    Ask {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_review <meta-dir> <target> <request…>` — validated by
    /// [`crate::tracked::parse`].
    Review {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_reply <meta-dir> [--as <agent>] <request-id> <message…>` — validated
    /// by [`crate::reply::parse`].
    Reply {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_withdraw <meta-dir> <request-id> <reason…>` — validated by
    /// [`crate::request_verb::parse`].
    Withdraw {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_accept <meta-dir> <request-id> <note…>` — validated by
    /// [`crate::request_verb::parse`].
    Accept {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_send <meta-dir> <target> <message…>` — validated by
    /// [`crate::send::parse`].
    Send {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_relay <meta-dir> <session[:agent]> <flags…>` — validated by
    /// [`crate::relay::parse`], then authorised against the caller pane.
    Relay {
        /// The helper directory; the caller's observed session selects the
        /// actual audit directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_interrupt <meta-dir> <target> [message…]` — validated by
    /// [`crate::interrupt::parse`].
    Interrupt {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_resubmit <meta-dir> [--cross-session] <target>` — validated by
    /// [`crate::resubmit::parse`].
    Resubmit {
        /// The session meta directory.
        dir: std::path::PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    EventsTail {
        /// The session meta directory the helper derives from `$0`.
        dir: PathBuf,
    },
    /// `_archive-preview <session-dir>` — the read-only archive preview tracer.
    ArchivePreview {
        /// The session directory `ae` resolved and path-checked before shimming.
        dir: PathBuf,
    },
    /// `_archive-publish <session-dir> <push-outcome> <push-ref> <preserved>
    /// <workdir> <archived-at>` — publishes the archive under its atomic claim.
    ArchivePublish {
        /// The session directory `ae` resolved and path-checked before shimming.
        dir: PathBuf,
        /// The git push outcome the caller recorded (`not-managed` when unmanaged).
        push_outcome: String,
        /// The pushed ref, or `-`.
        push_ref: String,
        /// The preserved work dir, or `-`.
        preserved: String,
        /// The work dir whose HEAD/range the core derives, or `-`.
        workdir: String,
        /// The archive instant the caller captured, validated by the core.
        archived_at: String,
    },
    /// `_archive-from-preflight <archive-root> <raw-uuid>` — the read-only
    /// `--from` preflight; prints `aid\thandover\tpending` or a named refusal.
    ArchiveFromPreflight {
        /// The archive root `ae` derived (`$AE_HOME/archive`).
        root: PathBuf,
        /// The `--from` argument, canonicalised and validated by the core.
        raw_uuid: String,
    },
    /// `_archive-purge <session-dir> <aid> <source-session> <parent-id>` —
    /// deletes this session's archive under the shared claim, durably.
    ArchivePurge {
        /// The session directory `ae` resolved and path-checked before shimming.
        dir: PathBuf,
        /// The canonical archive id to purge.
        aid: String,
        /// The exact session name that must own the archive (never a wildcard).
        source_session: String,
        /// The parent archive id this session launched from, or `-`.
        parent_id: String,
    },
    /// `_end-local-teardown <session-dir>` — removes the canonical session state
    /// of a local-mode session via the rename-to-tombstone commit boundary.
    EndLocalTeardown {
        /// The session directory (`_ae_core_try`'s injected meta dir).
        dir: PathBuf,
    },
    /// `_watchdog-run <meta-dir> [knob flags]` — run the watchdog daemon for a
    /// session until its session or its state goes away.
    WatchdogRun {
        /// The session's meta directory.
        dir: PathBuf,
        /// Every tunable, defaulted to the values a flagless call keeps.
        knobs: crate::watchdog_daemon::Knobs,
        /// `--step-channel <name>`: the test-only stepped pace
        /// ([`crate::watchdog_daemon::run_stepped`]); `None` keeps real time.
        step: Option<String>,
    },
    /// `_telegram-run <ae-home> [--config <p>] [--home <p>] [knob flags]` — run
    /// the Telegram bridge: inbound long poll plus outbound `say` forwarding.
    TelegramRun {
        /// Where the bridge reads its config, its secrets and its sessions.
        paths: crate::telegram::bridge::Paths,
        /// Every tunable, defaulted to the values a flagless call keeps.
        knobs: crate::telegram::bridge::Knobs,
    },
    /// `_launch-plan [--global <f>] [--local <f>] [--main <name>]
    /// [--workers <a,b>]` — validated by [`crate::identity::launch_plan`],
    /// which owns the flag grammar and its usage text.
    LaunchPlan {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_meta-init <dir> --base <file> [--replace]` — validated by
    /// [`crate::identity::meta_init`].
    MetaInit {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_spawn <dir> <name>` with `--using` or both `--role` and `--size`.
    /// [`crate::spawn::parse`] checks both forms.
    Spawn {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_relaunch <dir> <agent>` — validated by
    /// [`crate::seat_relaunch::run`].
    Relaunch {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_retire <dir> <name|%pane>` — validated by
    /// [`crate::spawn::run_retire`].
    Retire {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_end …` — validated by [`crate::lifecycle::end::run`].
    End {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_stop …` — validated by [`crate::lifecycle::run_stop`].
    Stop {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_session-menu …` — validated by [`crate::session_menu::parse`].
    SessionMenu {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_compact …` — validated by [`crate::lifecycle::compaction::run`].
    Compact {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_roster <dir> <subcommand> …` — validated by
    /// [`crate::identity::roster`].
    Roster {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_manifest-render <dir> …` — render the session's `workspace.md`.
    ManifestRender {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_context <dir> …` — render one seat's system-prompt context.
    Context {
        /// The session meta directory.
        dir: PathBuf,
        /// Everything after it, as typed.
        tail: Vec<String>,
    },
    /// `_monitor sweep <session-dir> [flags]` — one orchestrator sweep over the
    /// world `list` renders, against the session's own state file.
    Monitor {
        /// The session directory: its state file, and the `say` it delivers
        /// through.
        dir: PathBuf,
        /// Every tunable and switch, defaulted to the values a flagless call
        /// keeps.
        args: crate::monitor::Args,
    },
    /// `_net-probe <host> [--port <n>]` — resolve a name and report what the
    /// resolver did.
    NetProbe {
        /// The host to resolve.
        host: String,
        /// The port the resolved authority carries, defaulted to
        /// [`crate::netprobe::DEFAULT_PORT`].
        port: u16,
    },
    /// `_compact-freeze <session-dir> [--keep-history]` — resolves and emits
    /// the frozen compact tuple.
    CompactFreeze {
        /// The session directory the helper derives from `$0`.
        dir: PathBuf,
        /// `--keep-history`: override a config that opts into purging agent history.
        keep_history: bool,
    },
    /// `_compact-revalidate <dir> <tuple> [--when <label>] [--keep-history]` — the
    /// authorization gate, crossed after confirmation AND after the handover wait.
    CompactRevalidate {
        /// The session directory.
        dir: PathBuf,
        /// The frozen tuple from `_compact-freeze`.
        tuple: String,
        /// The driver's label for WHICH gate this is (e.g. "after
        /// confirmation", "after the handover wait"), so a refusal names the
        /// crossing.
        when: String,
        /// `--keep-history`, carried from the original invocation.
        keep_history: bool,
    },
    /// `_compact-archive <dir> <tuple> <archived-at> <push-outcome> <push-ref>
    /// <preserved> <workdir> [--keep-history]` — the first destructive stage: durable
    /// archive + recovery print, after proving the session stopped.
    CompactArchive {
        /// The session directory.
        dir: PathBuf,
        /// The frozen tuple (`0x1f`-separated) from `_compact-freeze` — the authorization.
        tuple: String,
        /// The ISO-8601 UTC instant the caller supplies (std cannot format one).
        archived_at: String,
        /// Git push outcome, `-` for a local compact.
        push_outcome: String,
        /// Git push ref, `-` for a local compact.
        push_ref: String,
        /// Preserved marker, `-` for a local compact.
        preserved: String,
        /// The recorded workdir, for the archive's git facts.
        workdir: String,
        /// `--keep-history`: carried from the original invocation so revalidation's
        /// purge-flip check agrees with what was authorized.
        keep_history: bool,
    },
    /// `_compact-teardown <dir> <tuple> [--keep-history]` — the second destructive
    /// stage: remove the live session and print the exec plan, once the archive is durable.
    CompactTeardown {
        /// The session directory.
        dir: PathBuf,
        /// The frozen tuple — re-validated before teardown.
        tuple: String,
        /// `--keep-history`, as [`Request::CompactArchive`].
        keep_history: bool,
    },
    /// `_compact-wait <dir> <ref> [--timeout <secs>]` — the bounded semantic-handover wait.
    CompactWait {
        /// The session directory.
        dir: PathBuf,
        /// The tracked handover request id to wait on.
        reference: String,
        /// The bound in seconds; [`crate::compact::DEFAULT_HANDOVER_SECS`] when `--timeout`
        /// is unset.
        timeout_secs: u64,
    },
    /// `_compact-cancel <dir> <ref>` — withdraw an outstanding compact handover request.
    CompactCancel {
        /// The session directory.
        dir: PathBuf,
        /// The tracked handover request id to withdraw.
        reference: String,
    },
    /// `_compact-memo-baseline <dir>` — print the current `memo.tsv` byte size.
    CompactMemoBaseline {
        /// The session directory.
        dir: PathBuf,
    },
    /// `_compact-find-outstanding <dir>` — print a still-pending compact handover ref.
    CompactFindOutstanding {
        /// The session directory.
        dir: PathBuf,
    },
    /// `_end-nonlocal-teardown <session-dir> [--preserve]` — removes the managed
    /// workdir (copy/worktree) and then the canonical state of a nonlocal session.
    EndNonlocalTeardown {
        /// The session directory (`_ae_core_try`'s injected meta dir).
        dir: PathBuf,
        /// `--preserve`: keep the workdir byte-for-byte (a no-origin session whose
        /// committed work lives only there), removing canonical state only.
        preserve: bool,
    },
    /// A usage error about a MISSING operand rather than an offending token.
    MissingOperand(&'static str),
    /// `doctor [--refresh [all|<session>]]` — validated by [`crate::doctor`].
    Doctor {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `init [flags]` — validated by [`crate::init`].
    Init {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `brief [session] [--all] [--since <dur>] [--seat <agent>]` — validated by
    /// [`crate::brief::parse`], which owns the flag grammar and its usage text.
    Brief {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `board [session…] [--since <ts>] [--json]` — validated by
    /// [`crate::board::parse`], which owns the flag grammar and its usage text.
    Board {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `app [session]` — the terminal UI; [`crate::app::run`] owns its argv.
    App {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `web [--port N] [--sign-out]` — the browser chat on 127.0.0.1; [`crate::web::run`] owns its argv.
    Web {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `chat [session] [--follow] [--all]` (`console` is a deprecated alias) — validated by
    /// [`crate::console::parse`], which owns the flag grammar and its usage text.
    Console {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_quota <dir>` — read configured clients' local quota snapshots.
    Quota {
        /// The session directory the helper derives from `$0`.
        dir: PathBuf,
    },
    /// `_usage <dir>` — read the caller session's agent transcripts.
    Usage {
        /// The session directory the helper derives from `$0`.
        dir: PathBuf,
    },
    /// `_usage <dir> --hourly` — read six UTC token buckets.
    UsageHourly {
        /// The session directory the helper derives from `$0`.
        dir: PathBuf,
    },
    /// `rename [old] <new>` — validated by [`crate::rename`].
    Rename {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `reseat <session> <agent> --using <profile[@client]> [--stop-unknown]` — validated by
    /// [`crate::reseat`].
    Reseat {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `refresh <session> [agent] [--expect-uuid <uuid>]`, validated by
    /// `crate::refresh`.
    Refresh {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_auto-reseat <dir> <slot> <key>` — validated by [`crate::autoreseat`].
    AutoReseat {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_self-reseat <dir> main <id>` — validated by [`crate::reseat::request`].
    SelfReseat {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_auto-effort <dir> <slot> <episode>` — validated by [`crate::effort`].
    AutoEffort {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_check-deps [--bash-major <n>]` — validated by [`crate::doctor`].
    CheckDeps {
        /// Everything after the subcommand, as typed.
        tail: Vec<String>,
    },
    /// `_run [--print] [--command-snapshot <cmd>] <session-dir> <slot>` —
    /// compose one seat's tool command and become it.
    Run {
        /// The session directory.
        dir: PathBuf,
        /// The seat to launch.
        slot: String,
        /// Report the composed plan instead of running it.
        print: bool,
        /// A launch-preflighted command that must not be re-read from config.
        command_snapshot: Option<String>,
    },
    /// First invocation of an automatically assigned seat, with its birth command.
    PickedRun(PathBuf, String, String),
    /// `_install --from <bundle-dir>` — publish a verified bundle.
    Install {
        /// The whole tail, validated by [`crate::install::run`] so the refusal
        /// text is the installer's own.
        tail: Vec<String>,
    },
    /// `_autoupgrade` — the silent detached release checker.
    Autoupgrade {
        /// Must be empty; the checker accepts no caller-controlled input.
        tail: Vec<String>,
    },
    /// `_cards-publish` — one turn of the instance cards.
    CardsPublish {
        /// Must be empty.
        tail: Vec<String>,
    },
    /// `_orchestrator-idle <watching session dir> <step> <cause> <basis> <start>`
    /// `<frame> <state> <awake-secs> [<main-rows-and-starts>]`.
    OrchestratorIdle {
        /// The whole tail, validated by [`crate::orchestrator::idle::run`].
        tail: Vec<String>,
    },
    /// `_shims-render <session-dir>` — republish one session's helper shims.
    ShimsRender {
        /// The session directory.
        dir: PathBuf,
        /// Everything after it, which must be nothing.
        tail: Vec<String>,
    },
    /// A token that is a usage error: an unknown top-level OPTION, or an unknown
    /// token in a `list`/`ls` tail.
    UsageError(String),
    /// A top-level NON-option token: a session name under the start grammar.
    LaunchCandidate(String),
}

/// Whether the core serves `word` as an entry of its own.
#[must_use]
pub fn serves(word: &str) -> bool {
    let argv = [word.to_owned()];
    !matches!(Request::parse(&argv), Request::LaunchCandidate(_))
}

impl Request {
    /// Classify `args` — argv WITHOUT the program name.
    ///
    /// # The two kinds of unrecognised token
    ///
    /// A token `list` does not know is a [`Request::UsageError`]. So is an
    /// unknown top-level OPTION — a `-`/`--` token the dispatcher does not
    /// define. A top-level token that is NOT option-shaped is neither: it is a
    /// session name under the start grammar, and becomes a
    /// [`Request::LaunchCandidate`].
    ///
    /// ```
    /// use ae::cli::Request;
    /// use ae::filters::{ListArgs, Scope};
    ///
    /// assert_eq!(Request::parse(&[]), Request::Help);
    /// assert_eq!(Request::parse(&["-V".to_owned()]), Request::Version);
    ///
    /// let Request::List(args) = Request::parse(&["ls".to_owned(), "--all".to_owned()]) else {
    ///     panic!("ls is the list command");
    /// };
    /// assert_eq!(args.selection.scope, Scope::All);
    /// assert_eq!(Request::parse(&["list".to_owned()]), Request::List(ListArgs::default()));
    ///
    /// // Option-shaped is a usage error; a bare word is a session name.
    /// assert_eq!(
    ///     Request::parse(&["--frobnicate".to_owned()]),
    ///     Request::UsageError("--frobnicate".to_owned())
    /// );
    /// assert_eq!(
    ///     Request::parse(&["my-feature".to_owned()]),
    ///     Request::LaunchCandidate("my-feature".to_owned())
    /// );
    /// ```
    ///
    /// # The internal helper surfaces: `_requests`, `_events-tail`, `_state`, `_goal`, `_memo`
    ///
    /// ```
    /// use ae::cli::Request;
    /// use ae::requests::Mode;
    ///
    /// let argv = ["_requests".to_owned(), "/s/tg1".to_owned(), "all".to_owned()];
    /// assert_eq!(
    ///     Request::parse(&argv),
    ///     Request::Requests { dir: "/s/tg1".into(), mode: Mode::All, limit: None }
    /// );
    /// // The mode defaults, exactly as the helper's `${1:-mine}` does.
    /// let argv = ["_requests".to_owned(), "/s/tg1".to_owned()];
    /// assert_eq!(
    ///     Request::parse(&argv),
    ///     Request::Requests { dir: "/s/tg1".into(), mode: Mode::Mine, limit: None }
    /// );
    /// ```
    #[must_use]
    #[allow(
        clippy::too_many_lines,
        reason = "one visible arm per command; operand grammars live in the named parsers below"
    )]
    pub fn parse(args: &[String]) -> Self {
        let Some((command, tail)) = args.split_first() else {
            return Self::Help;
        };
        match command.as_str() {
            "-h" | "--help" | "help" => Self::Help,
            "-V" | "--version" | "version" => Self::Version,
            "list" | "ls" => Self::parse_list(tail),
            "next" | "jump" => Self::Next {
                tail: tail.to_vec(),
            },
            "orchestrator" => Self::Orchestrator {
                tail: tail.to_vec(),
            },
            "brief" => Self::Brief {
                tail: tail.to_vec(),
            },
            "board" => Self::Board {
                tail: tail.to_vec(),
            },
            "chat" | "console" => Self::Console {
                tail: tail.to_vec(),
            },
            "app" => Self::App {
                tail: tail.to_vec(),
            },
            "web" => Self::Web {
                tail: tail.to_vec(),
            },
            QUOTA => Self::parse_dir(QUOTA, tail, |dir| Self::Quota { dir }),
            USAGE => Self::parse_usage(tail),
            SAY => Self::parse_dir_tail(SAY, tail, |dir, tail| Self::Say { dir, tail }),
            PEEK => Self::parse_dir_tail(PEEK, tail, |dir, tail| Self::Peek { dir, tail }),
            AGENTS => Self::parse_dir_tail(AGENTS, tail, |dir, tail| Self::Agents { dir, tail }),
            FOCUS => Self::parse_dir_tail(FOCUS, tail, |dir, tail| Self::Focus { dir, tail }),
            CAPTURE_SID => Self::parse_capture_sid(tail),
            REGISTER_SID => Self::parse_register_sid(tail),
            LAUNCH => Self::Launch {
                tail: tail.to_vec(),
            },
            DOCTOR => Self::Doctor {
                tail: tail.to_vec(),
            },
            INIT => Self::Init {
                tail: tail.to_vec(),
            },
            RENAME => Self::Rename {
                tail: tail.to_vec(),
            },
            RESEAT => Self::Reseat {
                tail: tail.to_vec(),
            },
            REFRESH => Self::Refresh {
                tail: tail.to_vec(),
            },
            AUTO_RESEAT => Self::AutoReseat {
                tail: tail.to_vec(),
            },
            SELF_RESEAT => Self::SelfReseat {
                tail: tail.to_vec(),
            },
            AUTO_EFFORT => Self::AutoEffort {
                tail: tail.to_vec(),
            },
            CHECK_DEPS => Self::CheckDeps {
                tail: tail.to_vec(),
            },
            RUN => Self::parse_run(tail),
            INSTALL => Self::Install {
                tail: tail.to_vec(),
            },
            AUTOUPGRADE => Self::Autoupgrade {
                tail: tail.to_vec(),
            },
            crate::cards::observer::COMMAND => Self::CardsPublish {
                tail: tail.to_vec(),
            },
            ORCHESTRATOR_IDLE => Self::OrchestratorIdle {
                tail: tail.to_vec(),
            },
            SHIMS_RENDER => Self::parse_dir_tail(SHIMS_RENDER, tail, |dir, tail| {
                Self::ShimsRender { dir, tail }
            }),
            REQUESTS => Self::parse_requests(tail),
            STATE => Self::parse_dir_tail(STATE, tail, |dir, tail| Self::State { dir, tail }),
            GOAL => Self::parse_dir_tail(GOAL, tail, |dir, tail| Self::Goal { dir, tail }),
            DESK => Self::parse_dir_tail(DESK, tail, |dir, tail| Self::Desk { dir, tail }),
            ASK => Self::parse_dir_tail(ASK, tail, |dir, tail| Self::Ask { dir, tail }),
            REVIEW => Self::parse_dir_tail(REVIEW, tail, |dir, tail| Self::Review { dir, tail }),
            REPLY => Self::parse_dir_tail(REPLY, tail, |dir, tail| Self::Reply { dir, tail }),
            WITHDRAW => {
                Self::parse_dir_tail(WITHDRAW, tail, |dir, tail| Self::Withdraw { dir, tail })
            }
            ACCEPT => Self::parse_dir_tail(ACCEPT, tail, |dir, tail| Self::Accept { dir, tail }),
            SEND => Self::parse_dir_tail(SEND, tail, |dir, tail| Self::Send { dir, tail }),
            RELAY => Self::parse_dir_tail(RELAY, tail, |dir, tail| Self::Relay { dir, tail }),
            INTERRUPT => {
                Self::parse_dir_tail(INTERRUPT, tail, |dir, tail| Self::Interrupt { dir, tail })
            }
            RESUBMIT => {
                Self::parse_dir_tail(RESUBMIT, tail, |dir, tail| Self::Resubmit { dir, tail })
            }
            MEMO => Self::parse_dir_tail(MEMO, tail, |dir, tail| Self::Memo { dir, tail }),
            EVENTS_TAIL => Self::parse_dir(EVENTS_TAIL, tail, |dir| Self::EventsTail { dir }),
            ARCHIVE_PUBLISH => Self::parse_archive_publish(tail),
            ARCHIVE_FROM_PREFLIGHT => Self::parse_archive_from_preflight(tail),
            ARCHIVE_PURGE => Self::parse_purge(tail),
            END_LOCAL_TEARDOWN => Self::parse_dir(END_LOCAL_TEARDOWN, tail, |dir| {
                Self::EndLocalTeardown { dir }
            }),
            END_NONLOCAL_TEARDOWN => Self::parse_end_nonlocal_teardown(tail),
            WATCHDOG_RUN => Self::parse_watchdog_run(tail),
            TELEGRAM_RUN => Self::parse_telegram_run(tail),
            WATCHDOG => Self::Watchdog {
                tail: tail.to_vec(),
            },
            TELEGRAM => Self::Telegram {
                tail: tail.to_vec(),
            },
            TEAMS => Self::Teams {
                tail: tail.to_vec(),
            },
            TEAMS_RUN => Self::TeamsRun {
                tail: tail.to_vec(),
            },
            MONITOR => Self::parse_monitor(tail),
            NET_PROBE => Self::parse_net_probe(tail),
            COMPACT_FREEZE => Self::parse_compact_freeze(tail),
            COMPACT_REVALIDATE => Self::parse_compact_revalidate(tail),
            COMPACT_ARCHIVE => Self::parse_compact_archive(tail),
            COMPACT_TEARDOWN => Self::parse_compact_teardown(tail),
            COMPACT_WAIT => Self::parse_compact_wait(tail),
            COMPACT_CANCEL => Self::parse_compact_cancel(tail),
            COMPACT_MEMO_BASELINE => Self::parse_dir(COMPACT_MEMO_BASELINE, tail, |dir| {
                Self::CompactMemoBaseline { dir }
            }),
            COMPACT_FIND_OUTSTANDING => Self::parse_dir(COMPACT_FIND_OUTSTANDING, tail, |dir| {
                Self::CompactFindOutstanding { dir }
            }),
            // Every flag is optional: a launch with no config files still
            // resolves (to a MainMissing violation), and the entry says so
            // itself rather than being told by argv that it asked wrong.
            LAUNCH_PLAN => Self::LaunchPlan {
                tail: tail.to_vec(),
            },
            META_INIT => {
                Self::parse_dir_tail(META_INIT, tail, |dir, tail| Self::MetaInit { dir, tail })
            }
            SPAWN => Self::parse_dir_tail(SPAWN, tail, |dir, tail| Self::Spawn { dir, tail }),
            RELAUNCH => {
                Self::parse_dir_tail(RELAUNCH, tail, |dir, tail| Self::Relaunch { dir, tail })
            }
            RETIRE => Self::parse_dir_tail(RETIRE, tail, |dir, tail| Self::Retire { dir, tail }),
            // The operand is a session NAME, and the entries validate it
            // themselves: `all`, a missing name and a bad flag are three
            // different refusals, and argv cannot tell them apart.
            END => Self::End {
                tail: tail.to_vec(),
            },
            STOP => Self::Stop {
                tail: tail.to_vec(),
            },
            SESSION_MENU => Self::SessionMenu {
                tail: tail.to_vec(),
            },
            READER => Self::Reader {
                tail: tail.to_vec(),
            },
            CONSOLE_TOGGLE => Self::ConsoleToggle {
                tail: tail.to_vec(),
            },
            ORCHESTRATOR_JUMP => Self::OrchestratorJump {
                tail: tail.to_vec(),
            },
            COMPACT => Self::Compact {
                tail: tail.to_vec(),
            },
            ROSTER => Self::parse_dir_tail(ROSTER, tail, |dir, tail| Self::Roster { dir, tail }),
            MANIFEST_RENDER => Self::parse_dir_tail(MANIFEST_RENDER, tail, |dir, tail| {
                Self::ManifestRender { dir, tail }
            }),
            CONTEXT => Self::parse_dir_tail(CONTEXT, tail, |dir, tail| Self::Context { dir, tail }),
            ARCHIVE_PREVIEW => {
                Self::parse_dir(ARCHIVE_PREVIEW, tail, |dir| Self::ArchivePreview { dir })
            }
            // Option-shaped first, because everything left over is a name and
            // not an error.
            other if other.starts_with('-') => Self::UsageError(other.to_owned()),
            other => Self::LaunchCandidate(other.to_owned()),
        }
    }

    /// Helpers that require a directory and leave the remaining grammar to their owner.
    fn parse_dir_tail(
        verb: &'static str,
        tail: &[String],
        build: fn(PathBuf, Vec<String>) -> Self,
    ) -> Self {
        match tail {
            [] => Self::MissingOperand(verb),
            [dir, rest @ ..] => build(dir.into(), rest.to_vec()),
        }
    }

    /// Helpers whose directory is their only operand; report the first extra word.
    fn parse_dir(verb: &'static str, tail: &[String], build: fn(PathBuf) -> Self) -> Self {
        match tail {
            [dir] => build(dir.into()),
            [_, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(verb),
        }
    }

    /// Live filters and the exclusive ended-history spelling share one command.
    fn parse_list(tail: &[String]) -> Self {
        if tail.iter().any(|arg| arg == "--ended") {
            return if tail.len() == 1 {
                Self::ListEnded
            } else {
                Self::UsageError(
                    "--ended cannot be combined with live filters or --json".to_owned(),
                )
            };
        }
        match ListArgs::parse(tail) {
            Ok(parsed) => Self::List(parsed),
            Err(UnknownFlag(token)) => Self::UsageError(token),
        }
    }

    /// `_usage <dir> [--hourly]`.
    fn parse_usage(tail: &[String]) -> Self {
        match tail {
            [dir, flag] if flag == "--hourly" => Self::UsageHourly { dir: dir.into() },
            [dir] => Self::Usage { dir: dir.into() },
            [_, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(USAGE),
        }
    }

    /// `_capture-sid <dir> <slot> <pane>`.
    fn parse_capture_sid(tail: &[String]) -> Self {
        match tail {
            [dir, slot, pane] => Self::CaptureSid {
                dir: dir.into(),
                slot: slot.clone(),
                pane: pane.clone(),
            },
            [_, _, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(CAPTURE_SID),
        }
    }

    /// `_register-sid <dir> <slot> [<id>]`.
    fn parse_register_sid(tail: &[String]) -> Self {
        match tail {
            [dir, slot] => Self::RegisterSid {
                dir: dir.into(),
                slot: slot.clone(),
                id: None,
            },
            [dir, slot, id] => Self::RegisterSid {
                dir: dir.into(),
                slot: slot.clone(),
                id: Some(id.clone()),
            },
            [_, _, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(REGISTER_SID),
        }
    }

    /// `_archive-publish <dir> <push-outcome> <push-ref> <preserved> <workdir> <archived-at>`.
    fn parse_archive_publish(tail: &[String]) -> Self {
        match tail {
            [dir, push_outcome, push_ref, preserved, workdir, archived_at] => {
                Self::ArchivePublish {
                    dir: dir.into(),
                    push_outcome: push_outcome.clone(),
                    push_ref: push_ref.clone(),
                    preserved: preserved.clone(),
                    workdir: workdir.clone(),
                    archived_at: archived_at.clone(),
                }
            }
            [_, _, _, _, _, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(ARCHIVE_PUBLISH),
        }
    }

    /// `_archive-from-preflight <root> <raw-uuid>`.
    fn parse_archive_from_preflight(tail: &[String]) -> Self {
        match tail {
            [root, raw_uuid] => Self::ArchiveFromPreflight {
                root: root.into(),
                raw_uuid: raw_uuid.clone(),
            },
            [_, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(ARCHIVE_FROM_PREFLIGHT),
        }
    }

    /// `_end-nonlocal-teardown <dir> [--preserve]`.
    fn parse_end_nonlocal_teardown(tail: &[String]) -> Self {
        match tail {
            [dir] => Self::EndNonlocalTeardown {
                dir: dir.into(),
                preserve: false,
            },
            [dir, flag] if flag == "--preserve" => Self::EndNonlocalTeardown {
                dir: dir.into(),
                preserve: true,
            },
            // `<dir> --preserve <extra> ...`: --preserve is valid here, so the
            // first UNEXPECTED token is the one after it — name that, not --preserve.
            [_, flag, extra, ..] if flag == "--preserve" => Self::UsageError(extra.clone()),
            [_, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(END_NONLOCAL_TEARDOWN),
        }
    }

    /// `_watchdog-run <dir> [knob flags]`.
    fn parse_watchdog_run(tail: &[String]) -> Self {
        match tail {
            [] => Self::MissingOperand(WATCHDOG_RUN),
            [dir, flags @ ..] => match watchdog_knobs(flags) {
                Ok((knobs, step)) => Self::WatchdogRun {
                    dir: dir.into(),
                    knobs,
                    step,
                },
                Err(word) => Self::UsageError(word),
            },
        }
    }

    /// `_telegram-run <ae-home> [path and knob flags]`.
    fn parse_telegram_run(tail: &[String]) -> Self {
        match tail {
            [] => Self::MissingOperand(TELEGRAM_RUN),
            [ae_home, flags @ ..] => match telegram_options(ae_home, flags) {
                Ok((paths, knobs)) => Self::TelegramRun { paths, knobs },
                Err(word) => Self::UsageError(word),
            },
        }
    }

    /// Read the clock only after a complete `sweep <dir>` prefix matches.
    fn parse_monitor(tail: &[String]) -> Self {
        match tail {
            [word, dir, flags @ ..] if word == crate::monitor::SWEEP => match monitor_args(flags) {
                Ok(parsed) => Self::Monitor {
                    dir: dir.into(),
                    args: parsed,
                },
                Err(word) => Self::UsageError(word),
            },
            // A subcommand that is not `sweep` is the offending word; a
            // `sweep` with no directory is the missing operand it is.
            [word, ..] if word != crate::monitor::SWEEP => Self::UsageError(word.clone()),
            _ => Self::MissingOperand(MONITOR),
        }
    }

    /// `_net-probe <host> [--port <n>]`.
    fn parse_net_probe(tail: &[String]) -> Self {
        match tail {
            [] => Self::MissingOperand(NET_PROBE),
            [host, flags @ ..] => match net_probe_port(flags) {
                Ok(port) => Self::NetProbe {
                    host: host.clone(),
                    port,
                },
                Err(word) => Self::UsageError(word),
            },
        }
    }

    /// `_compact-freeze <dir> [--keep-history]`.
    fn parse_compact_freeze(tail: &[String]) -> Self {
        match tail {
            [dir] => Self::CompactFreeze {
                dir: dir.into(),
                keep_history: false,
            },
            [dir, flag] if flag == "--keep-history" => Self::CompactFreeze {
                dir: dir.into(),
                keep_history: true,
            },
            // `<dir> --keep-history <extra> ...`: --keep-history is valid here, so
            // the first unexpected token is the one after it — name that.
            [_, flag, extra, ..] if flag == "--keep-history" => Self::UsageError(extra.clone()),
            [_, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(COMPACT_FREEZE),
        }
    }

    /// `_compact-revalidate <dir> <tuple> [--when <label>] [--keep-history]`.
    fn parse_compact_revalidate(tail: &[String]) -> Self {
        match tail {
            [dir, tuple] => Self::CompactRevalidate {
                dir: dir.into(),
                tuple: tuple.clone(),
                when: DEFAULT_REVALIDATE_WHEN.to_owned(),
                keep_history: false,
            },
            [dir, tuple, flag] if flag == "--keep-history" => Self::CompactRevalidate {
                dir: dir.into(),
                tuple: tuple.clone(),
                when: DEFAULT_REVALIDATE_WHEN.to_owned(),
                keep_history: true,
            },
            [dir, tuple, flag, label] if flag == "--when" => Self::CompactRevalidate {
                dir: dir.into(),
                tuple: tuple.clone(),
                when: label.clone(),
                keep_history: false,
            },
            [dir, tuple, flag, label, keep] if flag == "--when" && keep == "--keep-history" => {
                Self::CompactRevalidate {
                    dir: dir.into(),
                    tuple: tuple.clone(),
                    when: label.clone(),
                    keep_history: true,
                }
            }
            // `--when` with no label is a missing operand, as the helper reports.
            [_, _, flag] if flag == "--when" => Self::MissingOperand(COMPACT_REVALIDATE),
            [_, _, flag, _, extra, ..] if flag == "--when" => Self::UsageError(extra.clone()),
            [_, _, flag, extra, ..] if flag == "--keep-history" => Self::UsageError(extra.clone()),
            [_, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(COMPACT_REVALIDATE),
        }
    }

    /// `_compact-archive <dir> <tuple> <archived-at> <push-outcome> <push-ref> <preserved> <workdir> [--keep-history]`.
    fn parse_compact_archive(tail: &[String]) -> Self {
        match tail {
            [
                dir,
                tuple,
                archived_at,
                push_outcome,
                push_ref,
                preserved,
                workdir,
            ] => Self::CompactArchive {
                dir: dir.into(),
                tuple: tuple.clone(),
                archived_at: archived_at.clone(),
                push_outcome: push_outcome.clone(),
                push_ref: push_ref.clone(),
                preserved: preserved.clone(),
                workdir: workdir.clone(),
                keep_history: false,
            },
            [
                dir,
                tuple,
                archived_at,
                push_outcome,
                push_ref,
                preserved,
                workdir,
                flag,
            ] if flag == "--keep-history" => Self::CompactArchive {
                dir: dir.into(),
                tuple: tuple.clone(),
                archived_at: archived_at.clone(),
                push_outcome: push_outcome.clone(),
                push_ref: push_ref.clone(),
                preserved: preserved.clone(),
                workdir: workdir.clone(),
                keep_history: true,
            },
            [_, _, _, _, _, _, _, flag, extra, ..] if flag == "--keep-history" => {
                Self::UsageError(extra.clone())
            }
            [_, _, _, _, _, _, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(COMPACT_ARCHIVE),
        }
    }

    /// `_compact-teardown <dir> <tuple> [--keep-history]`.
    fn parse_compact_teardown(tail: &[String]) -> Self {
        match tail {
            [dir, tuple] => Self::CompactTeardown {
                dir: dir.into(),
                tuple: tuple.clone(),
                keep_history: false,
            },
            [dir, tuple, flag] if flag == "--keep-history" => Self::CompactTeardown {
                dir: dir.into(),
                tuple: tuple.clone(),
                keep_history: true,
            },
            [_, _, flag, extra, ..] if flag == "--keep-history" => Self::UsageError(extra.clone()),
            [_, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(COMPACT_TEARDOWN),
        }
    }

    /// `_compact-wait <dir> <ref> [--timeout <secs>]`.
    fn parse_compact_wait(tail: &[String]) -> Self {
        match tail {
            [dir, reference] => Self::CompactWait {
                dir: dir.into(),
                reference: reference.clone(),
                timeout_secs: crate::compact::DEFAULT_HANDOVER_SECS,
            },
            [dir, reference, flag, secs] if flag == "--timeout" => match secs.parse::<u64>() {
                Ok(n) => Self::CompactWait {
                    dir: dir.into(),
                    reference: reference.clone(),
                    timeout_secs: n,
                },
                Err(_) => Self::UsageError(secs.clone()),
            },
            [_, _, flag, _, extra, ..] if flag == "--timeout" => Self::UsageError(extra.clone()),
            [_, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(COMPACT_WAIT),
        }
    }

    /// `_compact-cancel <dir> <ref>`.
    fn parse_compact_cancel(tail: &[String]) -> Self {
        match tail {
            [dir, reference] => Self::CompactCancel {
                dir: dir.into(),
                reference: reference.clone(),
            },
            [_, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(COMPACT_CANCEL),
        }
    }

    /// `_archive-purge <session-dir> <aid> <source-session> <parent-id>`.
    fn parse_purge(tail: &[String]) -> Self {
        match tail {
            [dir, aid, source_session, parent_id] => Self::ArchivePurge {
                dir: dir.into(),
                aid: aid.clone(),
                source_session: source_session.clone(),
                parent_id: parent_id.clone(),
            },
            [_, _, _, _, extra, ..] => Self::UsageError(extra.clone()),
            _ => Self::MissingOperand(ARCHIVE_PURGE),
        }
    }

    /// `_requests <meta-dir> [mine|inbox|all] [--limit N]`: the directory is
    /// verbatim; bad options and a missing value exit 2, as a bad mode does.
    fn parse_requests(tail: &[String]) -> Self {
        let [dir, rest @ ..] = tail else {
            return Self::MissingOperand(REQUESTS);
        };
        if let [flag, args @ ..] = rest
            && matches!(flag.as_str(), "--verify" | "--show")
        {
            if let [id] = args {
                let dir = dir.into();
                let id = id.clone();
                return if flag == "--show" {
                    Self::RequestsShow { dir, id }
                } else {
                    Self::RequestsVerify { dir, id }
                };
            }
            return match args {
                [_, extra, ..] => Self::UsageError(extra.clone()),
                _ if flag == "--show" => Self::MissingOperand("requests --show"),
                _ => Self::MissingOperand("requests --verify"),
            };
        }
        let mut limit: Option<usize> = None;
        let mut operands: Vec<&String> = Vec::new();
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--limit" if limit.is_none() => {
                    let Some(value) = words.next() else {
                        return Self::MissingOperand("requests --limit");
                    };
                    match value.parse::<usize>() {
                        Ok(n) => limit = Some(n),
                        Err(_) => return Self::UsageError(value.clone()),
                    }
                }
                "--limit" => return Self::UsageError(word.clone()),
                option if option.starts_with("--") => return Self::UsageError(word.clone()),
                _ => operands.push(word),
            }
        }
        let token = match operands.as_slice() {
            [] => None,
            [mode] => Some(mode.as_str()),
            [_, extra, ..] => return Self::UsageError((*extra).clone()),
        };
        match Mode::parse(token) {
            Some(mode) => Self::Requests {
                dir: dir.into(),
                mode,
                limit,
            },
            // `token` is necessarily `Some` on this arm: `Mode::parse(None)` is
            // the documented `mine` default and cannot fail.
            None => Self::UsageError(token.unwrap_or_default().to_owned()),
        }
    }

    /// `_run [--print] [--command-snapshot <cmd>] <session-dir> <slot>`.
    fn parse_run(tail: &[String]) -> Self {
        let mut print = false;
        let mut command_snapshot = None;
        let mut picked = false;
        let mut operands: Vec<&String> = Vec::new();
        let mut words = tail.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--print" => print = true,
                "--picked" if !picked => picked = true,
                "--command-snapshot" if command_snapshot.is_none() => {
                    let Some(command) = words.next() else {
                        return Self::MissingOperand(RUN);
                    };
                    command_snapshot = Some(command.clone());
                }
                "--command-snapshot" | "--picked" => return Self::UsageError(word.clone()),
                _ => operands.push(word),
            }
        }
        match operands.as_slice() {
            [dir, slot] if picked => match command_snapshot {
                Some(cmd) if !print => Self::PickedRun(PathBuf::from(*dir), (*slot).clone(), cmd),
                _ => Self::UsageError("--picked".to_owned()),
            },
            [dir, slot] => Self::Run {
                dir: PathBuf::from(*dir),
                slot: (*slot).clone(),
                print,
                command_snapshot,
            },
            [_, _, extra, ..] => Self::UsageError((*extra).clone()),
            _ => Self::MissingOperand(RUN),
        }
    }

    /// The exit code **argv alone** decides, where argv decides one.
    #[must_use]
    pub fn exit_code(&self) -> Option<u8> {
        match self {
            Self::Version | Self::Help => Some(0),
            Self::UsageError(_) | Self::MissingOperand(_) => Some(2),
            Self::List(_)
            | Self::ListEnded
            | Self::Next { .. }
            | Self::Orchestrator { .. }
            | Self::Brief { .. }
            | Self::Board { .. }
            | Self::Console { .. }
            | Self::App { .. }
            | Self::Web { .. }
            | Self::Quota { .. }
            | Self::Usage { .. }
            | Self::UsageHourly { .. }
            | Self::LaunchCandidate(_)
            | Self::Requests { .. }
            | Self::RequestsVerify { .. }
            | Self::RequestsShow { .. }
            | Self::Say { .. }
            | Self::Peek { .. }
            | Self::Agents { .. }
            | Self::Focus { .. }
            | Self::Launch { .. }
            | Self::CaptureSid { .. }
            | Self::RegisterSid { .. }
            | Self::Doctor { .. }
            | Self::Init { .. }
            | Self::Rename { .. }
            | Self::Reseat { .. }
            | Self::Refresh { .. }
            | Self::AutoReseat { .. }
            | Self::SelfReseat { .. }
            | Self::AutoEffort { .. }
            | Self::CheckDeps { .. }
            | Self::Install { .. }
            | Self::Autoupgrade { .. }
            | Self::CardsPublish { .. }
            | Self::OrchestratorIdle { .. }
            | Self::ShimsRender { .. }
            | Self::PickedRun(..)
            | Self::Run { .. }
            | Self::State { .. }
            | Self::Goal { .. }
            | Self::Desk { .. }
            | Self::Memo { .. }
            | Self::Ask { .. }
            | Self::Review { .. }
            | Self::Reply { .. }
            | Self::Withdraw { .. }
            | Self::Accept { .. }
            | Self::Send { .. }
            | Self::Relay { .. }
            | Self::Interrupt { .. }
            | Self::Resubmit { .. }
            | Self::EventsTail { .. }
            | Self::ArchivePreview { .. }
            | Self::ArchivePublish { .. }
            | Self::ArchiveFromPreflight { .. }
            | Self::ArchivePurge { .. }
            | Self::EndLocalTeardown { .. }
            | Self::EndNonlocalTeardown { .. }
            | Self::WatchdogRun { .. }
            | Self::TelegramRun { .. }
            | Self::TeamsRun { .. }
            | Self::Watchdog { .. }
            | Self::Telegram { .. }
            | Self::Teams { .. }
            | Self::Monitor { .. }
            | Self::NetProbe { .. }
            | Self::CompactFreeze { .. }
            | Self::CompactRevalidate { .. }
            | Self::CompactArchive { .. }
            | Self::CompactTeardown { .. }
            | Self::CompactWait { .. }
            | Self::CompactCancel { .. }
            | Self::CompactMemoBaseline { .. }
            | Self::CompactFindOutstanding { .. }
            | Self::LaunchPlan { .. }
            | Self::MetaInit { .. }
            | Self::Roster { .. }
            | Self::Spawn { .. }
            | Self::Relaunch { .. }
            | Self::Retire { .. }
            | Self::End { .. }
            | Self::Stop { .. }
            | Self::SessionMenu { .. }
            | Self::Reader { .. }
            | Self::ConsoleToggle { .. }
            | Self::OrchestratorJump { .. }
            | Self::Compact { .. }
            | Self::ManifestRender { .. }
            | Self::Context { .. } => None,
        }
    }

    /// The SESSION directory this request's argv names, when it names one —
    /// the operand a helper link's position or an internal verb's first word
    /// carries. Exhaustive by construction: a new variant must say which it is.
    #[must_use]
    pub fn session_dir(&self) -> Option<&Path> {
        match self {
            Self::Say { dir, .. }
            | Self::Peek { dir, .. }
            | Self::Agents { dir, .. }
            | Self::Focus { dir, .. }
            | Self::CaptureSid { dir, .. }
            | Self::RegisterSid { dir, .. }
            | Self::Requests { dir, .. }
            | Self::RequestsVerify { dir, .. }
            | Self::RequestsShow { dir, .. }
            | Self::State { dir, .. }
            | Self::Goal { dir, .. }
            | Self::Desk { dir, .. }
            | Self::Memo { dir, .. }
            | Self::Ask { dir, .. }
            | Self::Review { dir, .. }
            | Self::Reply { dir, .. }
            | Self::Withdraw { dir, .. }
            | Self::Accept { dir, .. }
            | Self::Send { dir, .. }
            | Self::Relay { dir, .. }
            | Self::Interrupt { dir, .. }
            | Self::Resubmit { dir, .. }
            | Self::EventsTail { dir, .. }
            | Self::ArchivePreview { dir, .. }
            | Self::ArchivePublish { dir, .. }
            | Self::ArchivePurge { dir, .. }
            | Self::EndLocalTeardown { dir, .. }
            | Self::EndNonlocalTeardown { dir, .. }
            | Self::WatchdogRun { dir, .. }
            | Self::MetaInit { dir, .. }
            | Self::Spawn { dir, .. }
            | Self::Relaunch { dir, .. }
            | Self::Retire { dir, .. }
            | Self::Roster { dir, .. }
            | Self::ManifestRender { dir, .. }
            | Self::Context { dir, .. }
            | Self::Monitor { dir, .. }
            | Self::CompactFreeze { dir, .. }
            | Self::CompactRevalidate { dir, .. }
            | Self::CompactArchive { dir, .. }
            | Self::CompactTeardown { dir, .. }
            | Self::CompactWait { dir, .. }
            | Self::CompactCancel { dir, .. }
            | Self::CompactMemoBaseline { dir, .. }
            | Self::CompactFindOutstanding { dir, .. }
            | Self::Quota { dir, .. }
            | Self::Usage { dir, .. }
            | Self::UsageHourly { dir, .. }
            | Self::PickedRun(dir, ..)
            | Self::Run { dir, .. }
            | Self::ShimsRender { dir, .. } => Some(dir),
            Self::AutoReseat { tail } | Self::SelfReseat { tail } | Self::AutoEffort { tail } => {
                tail.first().map(Path::new)
            }
            Self::Version
            | Self::Help
            | Self::Next { .. }
            | Self::Orchestrator { .. }
            | Self::ConsoleToggle { .. }
            | Self::OrchestratorJump { .. }
            | Self::Reader { .. }
            | Self::Launch { .. }
            | Self::Watchdog { .. }
            | Self::Telegram { .. }
            | Self::Teams { .. }
            | Self::ArchiveFromPreflight { .. }
            | Self::TelegramRun { .. }
            | Self::TeamsRun { .. }
            | Self::LaunchPlan { .. }
            | Self::End { .. }
            | Self::Stop { .. }
            | Self::SessionMenu { .. }
            | Self::Compact { .. }
            | Self::NetProbe { .. }
            | Self::Doctor { .. }
            | Self::Init { .. }
            | Self::Brief { .. }
            | Self::Board { .. }
            | Self::App { .. }
            | Self::Web { .. }
            | Self::Console { .. }
            | Self::Rename { .. }
            | Self::Reseat { .. }
            | Self::Refresh { .. }
            | Self::CheckDeps { .. }
            | Self::Install { .. }
            | Self::Autoupgrade { .. }
            | Self::CardsPublish { .. }
            | Self::OrchestratorIdle { .. }
            | Self::LaunchCandidate(_)
            | Self::List(_)
            | Self::ListEnded
            | Self::MissingOperand(_)
            | Self::UsageError(_) => None,
        }
    }
}

/// Read the watchdog's knob flags — every one `--flag <number>`, in any order.
fn monitor_args(flags: &[String]) -> std::result::Result<crate::monitor::Args, String> {
    let mut args = crate::monitor::Args {
        now: crate::time::Timestamp::now().epoch(),
        ..crate::monitor::Args::default()
    };
    let mut rest = flags;
    while let [flag, tail @ ..] = rest {
        match flag.as_str() {
            "--init" => args.init = true,
            "--dry-run" => args.dry_run = true,
            "--no-notify" => args.notify = false,
            _ => {
                let Some((value, after)) = tail.split_first() else {
                    return Err(flag.clone());
                };
                match flag.as_str() {
                    "--now" => {
                        args.now = value.parse::<i64>().map_err(|_| value.clone())?;
                    }
                    "--quiet-secs" => {
                        args.quiet_secs = value.parse::<i64>().map_err(|_| value.clone())?;
                    }
                    "--liveness-sweeps" => {
                        args.liveness_sweeps = value.parse::<u64>().map_err(|_| value.clone())?;
                    }
                    "--format" => match value.as_str() {
                        "text" => args.format = crate::monitor::Format::Text,
                        "json" => args.format = crate::monitor::Format::Json,
                        _ => return Err(value.clone()),
                    },
                    _ => return Err(flag.clone()),
                }
                rest = after;
                continue;
            }
        }
        rest = tail;
    }
    Ok(args)
}

/// Read `_watchdog-run`'s knob flags, and its test-only `--step-channel`,
/// whose name must be one bare tmux channel word.
fn watchdog_knobs(
    flags: &[String],
) -> std::result::Result<(crate::watchdog_daemon::Knobs, Option<String>), String> {
    let mut knobs = crate::watchdog_daemon::Knobs::default();
    let mut step = None;
    let mut rest = flags;
    while let [flag, tail @ ..] = rest {
        let Some((value, after)) = tail.split_first() else {
            return Err(flag.clone());
        };
        let number = |text: &str| text.parse::<u64>().map_err(|_| text.to_owned());
        match flag.as_str() {
            "--interval" => knobs.interval_secs = number(value)?,
            "--quota-every-secs" => knobs.quota_every_secs = number(value)?,
            "--idle-nudge-secs" => knobs.idle_nudge_secs = number(value)?,
            "--stale-secs" => knobs.stale_secs = number(value)?,
            "--max-nudges" => knobs.max_nudges = count(value)?,
            "--throttle-alert-cycles" => knobs.throttle_alert_cycles = count(value)?,
            "--undelivered-max" => knobs.undelivered_max = count(value)?,
            "--quiet-beat-ms" => knobs.quiet_beat_ms = number(value)?,
            "--quiet-tries" => knobs.quiet_tries = size(value)?,
            "--quiet-panes-per-cycle" => knobs.quiet_panes_per_cycle = size(value)?,
            // The orchestrator cadence.
            "--sweep-secs" => knobs.sweep.sweep_secs = number(value)?,
            "--sweep-retry-secs" => knobs.sweep.retry_secs = number(value)?,
            "--sweep-retry-max" => knobs.sweep.retry_max = count(value)?,
            // The deferred Telegram revive's cadence.
            "--tg-supervise-secs" => knobs.tg_supervise_secs = number(value)?,
            "--awake-step-secs" => knobs.awake_step_secs = number(value)?,
            "--effort-leg-secs" => {
                let secs = i64::try_from(number(value)?).map_err(|_| value.clone())?;
                if secs == 0 {
                    return Err(value.clone());
                }
                knobs.effort_leg_secs = Some(secs);
            }
            "--step-channel" if crate::tmux::is_wake_channel(value) => step = Some(value.clone()),
            "--step-channel" => return Err(value.clone()),
            _ => return Err(flag.clone()),
        }
        rest = after;
    }
    if step.is_none() && flags.iter().any(|flag| flag == "--awake-step-secs") {
        return Err("--awake-step-secs".to_owned());
    }
    Ok((knobs, step))
}

/// Read `_telegram-run`'s paths and knobs.
fn telegram_options(
    ae_home: &str,
    flags: &[String],
) -> std::result::Result<
    (
        crate::telegram::bridge::Paths,
        crate::telegram::bridge::Knobs,
    ),
    String,
> {
    let mut paths = crate::telegram::bridge::Paths::under(ae_home);
    let mut knobs = crate::telegram::bridge::Knobs::default();
    let mut rest = flags;
    while let [flag, tail @ ..] = rest {
        if flag == "--once" {
            knobs.once = true;
            rest = tail;
            continue;
        }
        let Some((value, after)) = tail.split_first() else {
            return Err(flag.clone());
        };
        let seconds = |text: &str| {
            text.parse::<u64>()
                .map(std::time::Duration::from_secs)
                .map_err(|_| text.to_owned())
        };
        match flag.as_str() {
            "--config" => paths.config = value.into(),
            "--home" => paths.home = value.into(),
            "--limit" => knobs.inbound.limit = count(value)?,
            "--long-poll" => knobs.inbound.long_poll = seconds(value)?,
            "--outbound-interval" => knobs.outbound_interval = seconds(value)?,
            _ => return Err(flag.clone()),
        }
        rest = after;
    }
    Ok((paths, knobs))
}

/// Read `_net-probe`'s only flag: `--port <n>`.
fn net_probe_port(flags: &[String]) -> std::result::Result<u16, String> {
    match flags {
        [] => Ok(crate::netprobe::DEFAULT_PORT),
        [flag, value] if flag == "--port" => value.parse::<u16>().map_err(|_| value.clone()),
        // `--port <n> <extra> …`: --port is valid here, so the first UNEXPECTED
        // token is the one after its value — name that, not --port.
        [flag, _value, extra, ..] if flag == "--port" => Err(extra.clone()),
        [flag, ..] => Err(flag.clone()),
    }
}

/// A `u32` knob, or the offending word.
fn count(text: &str) -> std::result::Result<u32, String> {
    text.parse::<u32>().map_err(|_| text.to_owned())
}

/// A `usize` knob, or the offending word.
fn size(text: &str) -> std::result::Result<usize, String> {
    text.parse::<usize>().map_err(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{
        ARCHIVE_PREVIEW, ASK, COMPACT_ARCHIVE, COMPACT_CANCEL, COMPACT_FIND_OUTSTANDING,
        COMPACT_FREEZE, COMPACT_MEMO_BASELINE, COMPACT_REVALIDATE, COMPACT_TEARDOWN, COMPACT_WAIT,
        DEFAULT_REVALIDATE_WHEN, DESK, END_NONLOCAL_TEARDOWN, EVENTS_TAIL, GOAL, INIT, INTERRUPT,
        MEMO, NET_PROBE, QUOTA, RELAY, REPLY, REQUESTS, REVIEW, RUN, Request, SEND, STATE,
        TELEGRAM_RUN, USAGE, WATCHDOG_RUN,
    };
    use crate::filters::{ListArgs, Scope};
    use crate::requests::Mode;

    /// Every documented flag, as one list — used to prove DELEGATION rather
    /// than to re-test the grammar, which is [`crate::filters`]'s job.
    const EVERY_DOCUMENTED_FLAG: [&str; 10] = [
        "--running",
        "--all",
        "--stopped",
        "--needs-attn",
        "--needs-me",
        "--needs",
        "--attn",
        "--active",
        "--busy",
        "--json",
    ];

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn a_session_dir_operand_is_named_exactly_where_argv_carries_one() {
        let named = [
            argv(&[SEND, "/s/demo", "lead", "hi"]),
            argv(&[STATE, "/s/demo", "working"]),
            argv(&[RUN, "/s/demo", "main"]),
            argv(&[RUN, "--command-snapshot", "claude", "/s/demo", "main"]),
            argv(&[WATCHDOG_RUN, "/s/demo"]),
            argv(&[QUOTA, "/s/demo"]),
            argv(&["_capture-sid", "/s/demo", "main", "%1"]),
            argv(&["_auto-reseat", "/s/demo", "main", "k"]),
            argv(&[ARCHIVE_PREVIEW, "/s/demo"]),
            argv(&[COMPACT_FREEZE, "/s/demo"]),
        ];
        for words in named {
            let request = Request::parse(&words);
            assert_eq!(
                request.session_dir(),
                Some(std::path::Path::new("/s/demo")),
                "{words:?} -> {request:?}"
            );
        }
        for words in [
            argv(&["list"]),
            argv(&["version"]),
            argv(&[TELEGRAM_RUN, "/u/me/.ae"]),
            argv(&["_stop", "--supervise", "demo"]),
            argv(&["_autoupgrade"]),
            argv(&["demo"]),
        ] {
            let request = Request::parse(&words);
            assert_eq!(request.session_dir(), None, "{words:?} -> {request:?}");
        }
    }

    #[test]
    fn run_carries_one_command_snapshot_without_losing_its_operands() {
        let Request::Run {
            dir,
            slot,
            print,
            command_snapshot,
        } = Request::parse(&argv(&[
            RUN,
            "--print",
            "--command-snapshot",
            "claude --model fable",
            "/sessions/demo",
            "main",
        ]))
        else {
            panic!("the snapshot run parses");
        };
        assert_eq!(dir, std::path::Path::new("/sessions/demo"));
        assert_eq!(slot, "main");
        assert!(print);
        assert_eq!(command_snapshot.as_deref(), Some("claude --model fable"));
        assert_eq!(
            Request::parse(&argv(&[
                RUN,
                "--command-snapshot",
                "one",
                "--command-snapshot",
                "two",
                "/sessions/demo",
                "main",
            ])),
            Request::UsageError("--command-snapshot".to_owned())
        );
    }

    #[test]
    fn every_version_spelling_parses() {
        for arg in ["-V", "--version", "version"] {
            assert_eq!(Request::parse(&[arg.to_owned()]), Request::Version, "{arg}");
        }
    }

    #[test]
    fn every_help_spelling_parses() {
        for arg in ["-h", "--help", "help"] {
            assert_eq!(Request::parse(&[arg.to_owned()]), Request::Help, "{arg}");
        }
    }

    #[test]
    fn bare_argv_is_help() {
        assert_eq!(Request::parse(&[]), Request::Help);
    }

    #[test]
    fn init_carries_its_tail_to_the_config_command() {
        assert_eq!(
            Request::parse(&argv(&[INIT, "--yes", "--solo"])),
            Request::Init {
                tail: argv(&["--yes", "--solo"])
            }
        );
    }

    #[test]
    fn sc_022_an_unknown_option_is_carried_verbatim() {
        // One token, alone: what argv does with tokens AFTER a recognised one
        // is deliberately unruled, so nothing here may depend on it.
        assert_eq!(
            Request::parse(&argv(&["--frobnicate"])),
            Request::UsageError("--frobnicate".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&["-x"])),
            Request::UsageError("-x".to_owned())
        );
    }

    #[test]
    fn sc_022_a_top_level_bare_word_is_a_session_name_not_an_error() {
        // The colead veto, as a test: there is no unknown-subcommand phrase for
        // such a token to fall into.
        for word in ["my-feature", "frobnicate", "list-ish", "9lives"] {
            assert_eq!(
                Request::parse(&argv(&[word])),
                Request::LaunchCandidate(word.to_owned()),
                "{word}"
            );
        }
    }

    #[test]
    fn sc_022_option_shape_is_what_separates_the_two() {
        // The discriminator is the leading `-`, and nothing else.
        assert!(matches!(
            Request::parse(&argv(&["-"])),
            Request::UsageError(_)
        ));
        assert!(matches!(
            Request::parse(&argv(&["-frobnicate"])),
            Request::UsageError(_)
        ));
        assert!(matches!(
            Request::parse(&argv(&["frobnicate"])),
            Request::LaunchCandidate(_)
        ));
    }

    #[test]
    fn sc_022_argv_decides_the_usage_code_and_declines_to_decide_the_others() {
        assert_eq!(Request::Version.exit_code(), Some(0));
        assert_eq!(Request::Help.exit_code(), Some(0));
        assert_eq!(Request::UsageError("x".to_owned()).exit_code(), Some(2));
        // Neither of these is decidable from the command line alone, and a
        // number here would publish today's scaffold as tomorrow's contract.
        assert_eq!(Request::List(ListArgs::default()).exit_code(), None);
        assert_eq!(Request::LaunchCandidate("s".to_owned()).exit_code(), None);
    }

    #[test]
    fn sc_017a_bare_list_is_the_default_listing() {
        assert_eq!(
            Request::parse(&argv(&["list"])),
            Request::List(ListArgs::default())
        );
    }

    #[test]
    fn ls_is_the_same_command_as_list_for_every_argv_tail() {
        // `ls` is an alias of `list` — one command, two spellings.
        let tails: [&[&str]; 5] = [
            &[],
            &["--all"],
            &["--stopped", "--json"],
            &["--needs-attn", "--busy"],
            &["--frobnicate"],
        ];
        for tail in tails {
            let mut as_list = vec!["list"];
            as_list.extend_from_slice(tail);
            let mut as_ls = vec!["ls"];
            as_ls.extend_from_slice(tail);
            assert_eq!(
                Request::parse(&argv(&as_list)),
                Request::parse(&argv(&as_ls)),
                "{tail:?}"
            );
        }
    }

    #[test]
    fn every_documented_flag_reaches_the_one_parser_that_owns_it() {
        // DELEGATION, not the grammar: what each flag MEANS is pinned in
        // `filters`.
        for flag in EVERY_DOCUMENTED_FLAG {
            let expected = ListArgs::parse(&[flag]).expect("a documented flag");
            assert_eq!(
                Request::parse(&argv(&["list", flag])),
                Request::List(expected),
                "{flag}"
            );
        }
    }

    #[test]
    fn sc_521_the_whole_tail_is_parsed_not_just_the_first_flag() {
        // Only the first argument decides the COMMAND; inside `list` every
        // flag counts, and the last-distinct-selector rule needs all of them
        // to have been seen.
        let Request::List(args) = Request::parse(&argv(&["list", "--all", "--stopped", "--json"]))
        else {
            panic!("a list request");
        };
        assert_eq!(args.selection.scope, Scope::Stopped);
        assert!(args.json);
    }

    #[test]
    fn sc_022_an_unknown_flag_in_a_list_tail_is_a_usage_error() {
        let request = Request::parse(&argv(&["list", "--all", "--frobnicate"]));
        assert_eq!(request, Request::UsageError("--frobnicate".to_owned()));
        assert_eq!(request.exit_code(), Some(2));
    }

    #[test]
    fn sc_022_a_bare_word_in_a_list_tail_is_a_usage_error_unlike_at_top_level() {
        // The row draws the line by POSITION, not by shape: the same token is a
        // session name at top level and a usage error inside a list tail.
        let in_tail = Request::parse(&argv(&["list", "my-feature"]));
        assert_eq!(in_tail, Request::UsageError("my-feature".to_owned()));
        assert_eq!(in_tail.exit_code(), Some(2));
        assert_eq!(
            Request::parse(&argv(&["my-feature"])),
            Request::LaunchCandidate("my-feature".to_owned()),
            "the same word at top level is not an error at all"
        );
    }

    #[test]
    fn quota_helper_requires_exactly_its_session_directory() {
        assert_eq!(
            Request::parse(&[QUOTA.to_owned(), "/s/work".to_owned()]),
            Request::Quota {
                dir: "/s/work".into()
            }
        );
        assert_eq!(
            Request::parse(&[QUOTA.to_owned()]),
            Request::MissingOperand(QUOTA)
        );
        assert_eq!(
            Request::parse(&[QUOTA.to_owned(), "/s/work".to_owned(), "extra".to_owned()]),
            Request::UsageError("extra".to_owned())
        );
    }

    #[test]
    fn usage_helper_requires_exactly_its_session_directory() {
        assert_eq!(
            Request::parse(&[USAGE.to_owned(), "/s/work".to_owned()]),
            Request::Usage {
                dir: "/s/work".into()
            }
        );
        assert_eq!(
            Request::parse(&[USAGE.to_owned()]),
            Request::MissingOperand(USAGE)
        );
        assert_eq!(
            Request::parse(&[USAGE.to_owned(), "/s/work".to_owned(), "extra".to_owned()]),
            Request::UsageError("extra".to_owned())
        );
    }

    #[test]
    fn the_helper_spellings_all_begin_with_an_underscore() {
        // Not decoration: this is the property that keeps the usage-error rule
        // whole.
        for spelling in [
            REQUESTS,
            EVENTS_TAIL,
            ARCHIVE_PREVIEW,
            STATE,
            GOAL,
            DESK,
            MEMO,
            ASK,
            REVIEW,
            REPLY,
            SEND,
            RELAY,
            INTERRUPT,
            USAGE,
        ] {
            assert!(spelling.starts_with('_'), "{spelling}");
            assert!(
                !spelling.starts_with('-'),
                "{spelling}: not option-shaped either, or SC-022's first arm would take it"
            );
        }
    }

    #[test]
    fn requests_takes_a_directory_and_an_optional_mode() {
        assert_eq!(
            Request::parse(&argv(&[REQUESTS, "/s/tg1"])),
            Request::Requests {
                dir: "/s/tg1".into(),
                mode: Mode::Mine,
                limit: None
            },
            "the absent mode is `mine`, as the helper's ${{1:-mine}} is"
        );
        for (token, mode) in [
            ("mine", Mode::Mine),
            ("inbox", Mode::Inbox),
            ("all", Mode::All),
        ] {
            assert_eq!(
                Request::parse(&argv(&[REQUESTS, "/s/tg1", token])),
                Request::Requests {
                    dir: "/s/tg1".into(),
                    mode,
                    limit: None
                },
                "{token}"
            );
        }
    }

    #[test]
    fn requests_limit_rides_beside_the_mode_and_bad_limits_exit_two() {
        for words in [
            vec![REQUESTS, "/s/tg1", "all", "--limit", "3"],
            vec![REQUESTS, "/s/tg1", "--limit", "0"],
        ] {
            let request = Request::parse(&argv(&words));
            assert!(
                matches!(request, Request::Requests { limit: Some(_), .. }),
                "{words:?}"
            );
        }
        for tail in [
            vec![REQUESTS, "/s/tg1", "all", "--limit", "x"],
            vec![REQUESTS, "/s/tg1", "--limit", "1", "--limit", "2"],
            vec![REQUESTS, "/s/tg1", "--limit"],
        ] {
            assert_eq!(
                Request::parse(&argv(&tail)).exit_code(),
                Some(2),
                "{tail:?}"
            );
        }
    }

    #[test]
    fn events_tail_takes_a_directory_and_nothing_else() {
        assert_eq!(
            Request::parse(&argv(&[EVENTS_TAIL, "/s/tg1"])),
            Request::EventsTail {
                dir: "/s/tg1".into()
            }
        );
    }

    #[test]
    fn relay_keeps_its_directory_target_and_text_for_the_privilege_gate() {
        assert_eq!(
            Request::parse(&argv(&[
                RELAY,
                "/s/orchestrator",
                "work:lead",
                "ship",
                "it",
            ])),
            Request::Relay {
                dir: "/s/orchestrator".into(),
                tail: argv(&["work:lead", "ship", "it"]),
            }
        );
    }

    #[test]
    fn archive_preview_takes_a_directory_and_nothing_else() {
        assert_eq!(
            Request::parse(&argv(&[ARCHIVE_PREVIEW, "/s/tg1"])),
            Request::ArchivePreview {
                dir: "/s/tg1".into()
            }
        );
        assert_eq!(
            Request::parse(&argv(&[ARCHIVE_PREVIEW, "/s/tg1", "extra"])),
            Request::UsageError("extra".to_owned())
        );
    }

    #[test]
    fn a_helper_surface_with_no_directory_is_a_missing_operand_at_two() {
        for spelling in [
            REQUESTS,
            EVENTS_TAIL,
            ARCHIVE_PREVIEW,
            STATE,
            GOAL,
            DESK,
            MEMO,
            ASK,
            REVIEW,
            REPLY,
            SEND,
            RELAY,
            INTERRUPT,
            USAGE,
        ] {
            let request = Request::parse(&argv(&[spelling]));
            assert_eq!(request, Request::MissingOperand(spelling));
            assert_eq!(request.exit_code(), Some(2), "{spelling}");
        }
    }

    #[test]
    fn state_takes_a_directory_and_keeps_the_rest_for_the_state_module() {
        // argv is not validated here: the usage text is the helper's own and
        // lives beside the rule in `crate::state`.
        assert_eq!(
            Request::parse(&argv(&[STATE, "/s/tg1", "blocked", "on", "x"])),
            Request::State {
                dir: "/s/tg1".into(),
                tail: argv(&["blocked", "on", "x"]),
            }
        );
        assert_eq!(
            Request::parse(&argv(&[STATE, "/s/tg1"])).exit_code(),
            None,
            "argv alone does not decide a declaration's outcome"
        );
    }

    #[test]
    fn a_bad_mode_token_is_the_usage_code_and_not_the_frozen_one() {
        // D2's split: the pinned `1` belongs to the identity refusal, which
        // argv cannot see.
        let request = Request::parse(&argv(&[REQUESTS, "/s/tg1", "bogus"]));
        assert_eq!(request, Request::UsageError("bogus".to_owned()));
        assert_eq!(request.exit_code(), Some(2));
        assert_ne!(request.exit_code(), Some(1));
    }

    #[test]
    fn a_token_past_the_helper_grammar_is_a_usage_error_carrying_that_token() {
        assert_eq!(
            Request::parse(&argv(&[REQUESTS, "/s/tg1", "all", "extra"])),
            Request::UsageError("extra".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[EVENTS_TAIL, "/s/tg1", "extra"])),
            Request::UsageError("extra".to_owned())
        );
    }

    #[test]
    fn a_directory_is_taken_verbatim_however_it_is_spelled() {
        // The runner hands over whatever `<AE_HOME>/sessions/<name>` expanded
        // to.
        for path in ["/s/tg1", "relative/tg1", "all", "--json", ""] {
            assert_eq!(
                Request::parse(&argv(&[REQUESTS, path, "all"])),
                Request::Requests {
                    dir: path.into(),
                    mode: Mode::All,
                    limit: None
                },
                "{path}"
            );
        }
    }

    #[test]
    fn a_helper_surface_declines_to_decide_its_exit_code_from_argv() {
        for words in [
            vec![REQUESTS, "/s/tg1", "all"],
            vec![EVENTS_TAIL, "/s/tg1"],
            vec![ARCHIVE_PREVIEW, "/s/tg1"],
        ] {
            assert_eq!(
                Request::parse(&argv(&words)).exit_code(),
                None,
                "{words:?}: an identity refusal and a follow are not argv facts"
            );
        }
    }

    #[test]
    fn a_list_that_parsed_is_never_a_usage_error() {
        for tail in [vec!["list"], vec!["ls", "--all", "--json"]] {
            assert_ne!(
                Request::parse(&argv(&tail)).exit_code(),
                Some(2),
                "{tail:?}"
            );
        }
    }

    #[test]
    fn nonlocal_teardown_parses_dir_with_optional_preserve() {
        assert_eq!(
            Request::parse(&argv(&[END_NONLOCAL_TEARDOWN, "/s/tg1"])),
            Request::EndNonlocalTeardown {
                dir: "/s/tg1".into(),
                preserve: false,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[END_NONLOCAL_TEARDOWN, "/s/tg1", "--preserve"])),
            Request::EndNonlocalTeardown {
                dir: "/s/tg1".into(),
                preserve: true,
            }
        );
    }

    #[test]
    fn nonlocal_teardown_usage_error_names_the_first_unexpected_token() {
        // --preserve is a VALID token here, so for `<dir> --preserve <extra>`
        // the offending token the UsageError must carry is <extra>, never the
        // valid --preserve.
        assert_eq!(
            Request::parse(&argv(&[
                END_NONLOCAL_TEARDOWN,
                "/s/tg1",
                "--preserve",
                "extra"
            ])),
            Request::UsageError("extra".to_owned())
        );
        // Without --preserve, the first token after the operand is itself the
        // offender and is named verbatim (an unknown flag included).
        assert_eq!(
            Request::parse(&argv(&[END_NONLOCAL_TEARDOWN, "/s/tg1", "bogus"])),
            Request::UsageError("bogus".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[END_NONLOCAL_TEARDOWN, "/s/tg1", "bogus", "extra"])),
            Request::UsageError("bogus".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[END_NONLOCAL_TEARDOWN, "/s/tg1", "--frob"])),
            Request::UsageError("--frob".to_owned())
        );
    }

    #[test]
    fn compact_revalidate_parses_dir_tuple_and_optional_keep_history() {
        // No --when: the default single-gate label, so a caller that omits it
        // is not mislabelled.
        assert_eq!(
            Request::parse(&argv(&[COMPACT_REVALIDATE, "/s/d", "t\u{1f}u"])),
            Request::CompactRevalidate {
                dir: "/s/d".into(),
                tuple: "t\u{1f}u".to_owned(),
                when: DEFAULT_REVALIDATE_WHEN.to_owned(),
                keep_history: false,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_REVALIDATE, "/s/d", "t", "--keep-history"])),
            Request::CompactRevalidate {
                dir: "/s/d".into(),
                tuple: "t".to_owned(),
                when: DEFAULT_REVALIDATE_WHEN.to_owned(),
                keep_history: true,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_REVALIDATE, "/s/d", "t", "bogus"])),
            Request::UsageError("bogus".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_REVALIDATE])),
            Request::MissingOperand(COMPACT_REVALIDATE)
        );
    }

    #[test]
    fn compact_revalidate_carries_the_gate_label_and_keep_history_together() {
        // The label is a whole argv element, spaces and all — the two crossings are named
        // "after confirmation" and "after the handover wait", and a refusal must print which.
        assert_eq!(
            Request::parse(&argv(&[
                COMPACT_REVALIDATE,
                "/s/d",
                "t",
                "--when",
                "after the handover wait",
            ])),
            Request::CompactRevalidate {
                dir: "/s/d".into(),
                tuple: "t".to_owned(),
                when: "after the handover wait".to_owned(),
                keep_history: false,
            }
        );
        // --when composes with --keep-history, in that order.
        assert_eq!(
            Request::parse(&argv(&[
                COMPACT_REVALIDATE,
                "/s/d",
                "t",
                "--when",
                "after confirmation",
                "--keep-history",
            ])),
            Request::CompactRevalidate {
                dir: "/s/d".into(),
                tuple: "t".to_owned(),
                when: "after confirmation".to_owned(),
                keep_history: true,
            }
        );
        // --when with no label names the flag as the missing operand, not a silent default.
        assert_eq!(
            Request::parse(&argv(&[COMPACT_REVALIDATE, "/s/d", "t", "--when"])),
            Request::MissingOperand(COMPACT_REVALIDATE)
        );
        // A stray token after a complete --when form is the usage error it names.
        assert_eq!(
            Request::parse(&argv(&[
                COMPACT_REVALIDATE,
                "/s/d",
                "t",
                "--when",
                "x",
                "bogus"
            ])),
            Request::UsageError("bogus".to_owned())
        );
    }

    #[test]
    fn compact_teardown_parses_dir_tuple_and_optional_keep_history() {
        assert_eq!(
            Request::parse(&argv(&[COMPACT_TEARDOWN, "/s/d", "t"])),
            Request::CompactTeardown {
                dir: "/s/d".into(),
                tuple: "t".to_owned(),
                keep_history: false,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_TEARDOWN, "/s/d", "t", "--keep-history"])),
            Request::CompactTeardown {
                dir: "/s/d".into(),
                tuple: "t".to_owned(),
                keep_history: true,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_TEARDOWN, "/s/d", "t", "bogus"])),
            Request::UsageError("bogus".to_owned())
        );
    }

    #[test]
    fn compact_wait_parses_dir_ref_and_optional_timeout() {
        assert_eq!(
            Request::parse(&argv(&[COMPACT_WAIT, "/s/d", "r1"])),
            Request::CompactWait {
                dir: "/s/d".into(),
                reference: "r1".to_owned(),
                timeout_secs: super::super::super::compact::DEFAULT_HANDOVER_SECS,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_WAIT, "/s/d", "r1", "--timeout", "45"])),
            Request::CompactWait {
                dir: "/s/d".into(),
                reference: "r1".to_owned(),
                timeout_secs: 45,
            }
        );
        // A non-numeric timeout is a usage error, not a silent default.
        assert_eq!(
            Request::parse(&argv(&[COMPACT_WAIT, "/s/d", "r1", "--timeout", "soon"])),
            Request::UsageError("soon".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_WAIT, "/s/d", "r1", "bogus"])),
            Request::UsageError("bogus".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_WAIT])),
            Request::MissingOperand(COMPACT_WAIT)
        );
    }

    #[test]
    fn compact_cancel_parses_dir_and_ref() {
        assert_eq!(
            Request::parse(&argv(&[COMPACT_CANCEL, "/s/d", "r1"])),
            Request::CompactCancel {
                dir: "/s/d".into(),
                reference: "r1".to_owned(),
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_CANCEL, "/s/d", "r1", "bogus"])),
            Request::UsageError("bogus".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_CANCEL])),
            Request::MissingOperand(COMPACT_CANCEL)
        );
    }

    #[test]
    fn compact_memo_baseline_and_find_outstanding_take_only_a_dir() {
        assert_eq!(
            Request::parse(&argv(&[COMPACT_MEMO_BASELINE, "/s/d"])),
            Request::CompactMemoBaseline { dir: "/s/d".into() }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_MEMO_BASELINE, "/s/d", "x"])),
            Request::UsageError("x".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_MEMO_BASELINE])),
            Request::MissingOperand(COMPACT_MEMO_BASELINE)
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FIND_OUTSTANDING, "/s/d"])),
            Request::CompactFindOutstanding { dir: "/s/d".into() }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FIND_OUTSTANDING])),
            Request::MissingOperand(COMPACT_FIND_OUTSTANDING)
        );
    }

    #[test]
    fn compact_archive_parses_seven_positionals_and_optional_keep_history() {
        let seven = [
            COMPACT_ARCHIVE,
            "/s/d",
            "tup",
            "2026-01-01T00:00:00Z",
            "-",
            "-",
            "-",
            "-",
        ];
        assert_eq!(
            Request::parse(&argv(&seven)),
            Request::CompactArchive {
                dir: "/s/d".into(),
                tuple: "tup".to_owned(),
                archived_at: "2026-01-01T00:00:00Z".to_owned(),
                push_outcome: "-".to_owned(),
                push_ref: "-".to_owned(),
                preserved: "-".to_owned(),
                workdir: "-".to_owned(),
                keep_history: false,
            }
        );
        let with_flag = [seven.as_slice(), &["--keep-history"]].concat();
        assert!(matches!(
            Request::parse(&argv(&with_flag)),
            Request::CompactArchive {
                keep_history: true,
                ..
            }
        ));
        // Too few positionals → missing operand; a ninth token is the offender.
        assert_eq!(
            Request::parse(&argv(&[COMPACT_ARCHIVE, "/s/d", "tup"])),
            Request::MissingOperand(COMPACT_ARCHIVE)
        );
        let extra = [seven.as_slice(), &["extra"]].concat();
        assert_eq!(
            Request::parse(&argv(&extra)),
            Request::UsageError("extra".to_owned())
        );
    }

    #[test]
    fn net_probe_takes_a_host_and_defaults_its_port() {
        assert_eq!(
            Request::parse(&argv(&[NET_PROBE, "api.telegram.org"])),
            Request::NetProbe {
                host: "api.telegram.org".to_owned(),
                port: crate::netprobe::DEFAULT_PORT,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[NET_PROBE, "example.test", "--port", "80"])),
            Request::NetProbe {
                host: "example.test".to_owned(),
                port: 80,
            }
        );
    }

    #[test]
    fn net_probe_never_guesses_a_port_it_was_asked_for() {
        // Every one of these names the offending WORD and exits 2 — a knob the
        // caller typed is never silently replaced by the default.
        for (argv_words, offender) in [
            (vec![NET_PROBE, "h", "--port"], "--port"),
            (vec![NET_PROBE, "h", "--port", "https"], "https"),
            (vec![NET_PROBE, "h", "--port", "70000"], "70000"),
            (vec![NET_PROBE, "h", "--port", "80", "extra"], "extra"),
            (vec![NET_PROBE, "h", "--nope"], "--nope"),
        ] {
            let request = Request::parse(&argv(&argv_words));
            assert_eq!(
                request,
                Request::UsageError(offender.to_owned()),
                "{argv_words:?}"
            );
            assert_eq!(request.exit_code(), Some(2));
        }
    }

    #[test]
    fn net_probe_without_a_host_is_a_missing_operand() {
        assert_eq!(
            Request::parse(&argv(&[NET_PROBE])),
            Request::MissingOperand(NET_PROBE)
        );
        assert_eq!(
            Request::parse(&argv(&[NET_PROBE])).exit_code(),
            Some(2),
            "no host is a usage error"
        );
    }

    #[test]
    fn a_lookup_is_not_decided_by_argv() {
        // `None` is the honest answer: whether this exits 0 or 1 depends on
        // what a resolver says, which the command line does not contain.
        assert_eq!(
            Request::parse(&argv(&[NET_PROBE, "localhost"])).exit_code(),
            None
        );
    }

    #[test]
    fn nonlocal_teardown_bare_is_a_missing_operand() {
        assert_eq!(
            Request::parse(&argv(&[END_NONLOCAL_TEARDOWN])).exit_code(),
            Some(2),
            "no session dir is a usage error"
        );
    }

    #[test]
    fn telegram_run_derives_both_paths_from_ae_home_when_they_are_not_given() {
        // The conventional layout is not restated by the caller: AE_HOME is
        // given, and everything else follows from it.
        let Request::TelegramRun { paths, knobs } =
            Request::parse(&argv(&[TELEGRAM_RUN, "/home/me/.ae"]))
        else {
            panic!("_telegram-run must parse with only an ae home");
        };
        assert_eq!(paths.ae_home, std::path::PathBuf::from("/home/me/.ae"));
        assert_eq!(
            paths.config,
            std::path::PathBuf::from("/home/me/.ae/config")
        );
        assert_eq!(paths.home, std::path::PathBuf::from("/home/me"));
        assert_eq!(knobs, crate::telegram::bridge::Knobs::default());
    }

    #[test]
    fn telegram_run_reads_every_flag_in_any_order() {
        let Request::TelegramRun { paths, knobs } = Request::parse(&argv(&[
            TELEGRAM_RUN,
            "/ae",
            "--long-poll",
            "7",
            "--once",
            "--home",
            "/elsewhere",
            "--limit",
            "3",
            "--outbound-interval",
            "9",
            "--config",
            "/etc/ae.conf",
        ])) else {
            panic!("every flag must parse in any order");
        };
        assert_eq!(paths.config, std::path::PathBuf::from("/etc/ae.conf"));
        assert_eq!(paths.home, std::path::PathBuf::from("/elsewhere"));
        assert_eq!(knobs.inbound.limit, 3);
        assert_eq!(knobs.inbound.long_poll, std::time::Duration::from_secs(7));
        assert_eq!(knobs.outbound_interval, std::time::Duration::from_secs(9));
        assert!(knobs.once);
    }

    #[test]
    fn a_telegram_knob_the_daemon_cannot_read_is_a_usage_error_not_a_default() {
        // Same rule as the watchdog's: silently defaulting a knob the caller
        // meant to set would run a cadence nobody chose.
        for bad in [
            vec![TELEGRAM_RUN, "/ae", "--nope", "1"],
            vec![TELEGRAM_RUN, "/ae", "--limit", "twelve"],
            vec![TELEGRAM_RUN, "/ae", "--long-poll"],
        ] {
            assert!(
                matches!(Request::parse(&argv(&bad)), Request::UsageError(_)),
                "{bad:?} was accepted"
            );
        }
        assert_eq!(
            Request::parse(&argv(&[TELEGRAM_RUN])),
            Request::MissingOperand(TELEGRAM_RUN)
        );
    }

    #[test]
    fn watchdog_run_defaults_every_knob_a_flagless_call_omits() {
        // A flagless call passes the default cadence: this entry must run it
        // rather than invent one.
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo"])),
            Request::WatchdogRun {
                dir: "/s/demo".into(),
                knobs: crate::watchdog_daemon::Knobs::default(),
                step: None,
            }
        );
    }

    #[test]
    fn watchdog_run_reads_every_knob_in_any_order() {
        let Request::WatchdogRun { dir, knobs, .. } = Request::parse(&argv(&[
            WATCHDOG_RUN,
            "/s/demo",
            "--quiet-tries",
            "9",
            "--interval",
            "30",
            "--stale-secs",
            "120",
            "--max-nudges",
            "1",
            "--throttle-alert-cycles",
            "7",
            "--undelivered-max",
            "4",
            "--quiet-beat-ms",
            "250",
            "--quiet-panes-per-cycle",
            "3",
            "--sweep-retry-max",
            "2",
            "--sweep-secs",
            "600",
            "--quota-every-secs",
            "420",
            "--idle-nudge-secs",
            "360",
            "--sweep-retry-secs",
            "45",
        ])) else {
            panic!("the knob flags did not parse");
        };
        assert_eq!(dir, std::path::PathBuf::from("/s/demo"));
        assert_eq!(knobs.interval_secs, 30);
        assert_eq!(knobs.stale_secs, 120);
        assert_eq!(knobs.max_nudges, 1);
        assert_eq!(knobs.throttle_alert_cycles, 7);
        assert_eq!(knobs.undelivered_max, 4);
        assert_eq!(knobs.quiet_beat_ms, 250);
        assert_eq!(knobs.quiet_tries, 9);
        assert_eq!(knobs.quiet_panes_per_cycle, 3);
        assert_eq!(knobs.quota_every_secs, 420);
        assert_eq!(knobs.idle_nudge_secs, 360);
        assert_eq!(knobs.sweep.sweep_secs, 600);
        assert_eq!(knobs.sweep.retry_secs, 45);
        assert_eq!(knobs.sweep.retry_max, 2);
    }

    #[test]
    fn watchdog_run_takes_a_step_channel_beside_the_knobs_and_names_a_bad_one() {
        let parsed = Request::parse(&argv(&[
            WATCHDOG_RUN,
            "/s/demo",
            "--interval",
            "1",
            "--step-channel",
            "rig_7-a",
        ]));
        let knobs = crate::watchdog_daemon::Knobs {
            interval_secs: 1,
            ..crate::watchdog_daemon::Knobs::default()
        };
        assert_eq!(
            parsed,
            Request::WatchdogRun {
                dir: "/s/demo".into(),
                knobs,
                step: Some("rig_7-a".to_owned()),
            }
        );
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--step-channel", "a b"])),
            Request::UsageError("a b".to_owned())
        );
    }

    #[test]
    fn a_configured_zero_sweep_reaches_the_daemon_as_a_zero() {
        // A `0` is a VALUE, not an omission: it means "no sweep branch", and
        // defaulting it to 300 would start prompting a session whose operator
        // turned the cadence off.
        let Request::WatchdogRun { knobs, .. } =
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--sweep-secs", "0"]))
        else {
            panic!("the knob flags did not parse");
        };
        assert_eq!(knobs.sweep.sweep_secs, 0);
        assert!(!knobs.sweep.enabled());
        let Request::WatchdogRun { knobs, .. } =
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--quota-every-secs", "0"]))
        else {
            panic!("the knob flags did not parse");
        };
        assert_eq!(knobs.quota_every_secs, 0);
        let Request::WatchdogRun { knobs, .. } =
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--idle-nudge-secs", "0"]))
        else {
            panic!("the knob flags did not parse");
        };
        assert_eq!(knobs.idle_nudge_secs, 0);
        let Request::WatchdogRun { knobs, .. } = Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo"]))
        else {
            panic!("the flagless call did not parse");
        };
        assert_eq!(knobs.sweep.sweep_secs, 300);
        assert!(knobs.sweep.enabled());
    }

    #[test]
    fn a_knob_the_daemon_cannot_read_is_a_usage_error_not_a_default() {
        // Silently defaulting a knob the caller meant to set would run a cadence
        // nobody chose — and a watchdog is not a place to guess.
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--interval", "soon"])),
            Request::UsageError("soon".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[
                WATCHDOG_RUN,
                "/s/demo",
                "--quota-every-secs",
                "soon",
            ])),
            Request::UsageError("soon".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--interval"])),
            Request::UsageError("--interval".to_owned()),
            "a flag with no value names the flag"
        );
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--telegram", "on"])),
            Request::UsageError("--telegram".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN])),
            Request::MissingOperand(WATCHDOG_RUN)
        );
        // A usage error is 2, kept distinct from "it went wrong".
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo", "--interval", "soon"])).exit_code(),
            Some(2)
        );
        // The run itself answers None: argv does not decide how it ends.
        assert_eq!(
            Request::parse(&argv(&[WATCHDOG_RUN, "/s/demo"])).exit_code(),
            None
        );
    }

    #[test]
    fn compact_freeze_parses_dir_with_optional_keep_history() {
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FREEZE, "/s/tg1"])),
            Request::CompactFreeze {
                dir: "/s/tg1".into(),
                keep_history: false,
            }
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FREEZE, "/s/tg1", "--keep-history"])),
            Request::CompactFreeze {
                dir: "/s/tg1".into(),
                keep_history: true,
            }
        );
    }

    #[test]
    fn compact_freeze_usage_error_names_the_first_unexpected_token() {
        // --keep-history is valid, so for `<dir> --keep-history <extra>` the offending
        // token is <extra>, not the valid flag.
        assert_eq!(
            Request::parse(&argv(&[
                COMPACT_FREEZE,
                "/s/tg1",
                "--keep-history",
                "extra"
            ])),
            Request::UsageError("extra".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FREEZE, "/s/tg1", "bogus"])),
            Request::UsageError("bogus".to_owned())
        );
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FREEZE, "/s/tg1", "--frob"])),
            Request::UsageError("--frob".to_owned())
        );
    }

    #[test]
    fn compact_freeze_bare_is_a_missing_operand() {
        assert_eq!(
            Request::parse(&argv(&[COMPACT_FREEZE])).exit_code(),
            Some(2),
            "no session dir is a usage error"
        );
    }
}
