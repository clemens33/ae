//! `_launch`: a whole session, created or resumed, as ONE core operation.
//!
//! The whole launch path: the flag parse, the explicit session name, the
//! teardown tombstones, the `--from` preflight, the
//! working-directory modes, the tmux session and its layout, the meta publish,
//! the session assets, the pane commands and their readiness-gated paste, the
//! monitor panes, and the attach.

use std::io::{self, IsTerminal as _, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{self, IdentityConfig, Seat};
use crate::inventory::ServerId;
use crate::launch::{self, PENDING};
use crate::meta::{self, Meta, ServerSelector};
use crate::session_tmux::{
    Op, Split, TmuxArgv, argv, interpret_pane_id, picker_launcher, status_bindings_argv,
};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::tool::ToolKind;
use crate::{deliver, roster, tmux, transport};

pub(crate) mod assets;
#[cfg(test)]
#[path = "session_launch/banked_trim_spec.rs"]
mod banked_trim_spec;
#[cfg(test)]
#[path = "session_launch/blocknotice_trim_spec.rs"]
mod blocknotice_trim_spec;
mod caller;
pub(crate) mod capture;
#[cfg(test)]
mod codexwatch_spec;
#[cfg(test)]
#[path = "session_launch/effort_trim_bounded_spec.rs"]
mod effort_trim_bounded_spec;
#[cfg(test)]
#[path = "session_launch/effort_trim_damage_spec.rs"]
mod effort_trim_damage_spec;
#[cfg(test)]
#[path = "session_launch/effort_trim_spec.rs"]
mod effort_trim_spec;
pub(crate) mod name;
mod overrides;
mod plan;
#[cfg(test)]
#[path = "../../tests/it/planattach_spec.rs"]
mod planattach_spec;
mod preflight;
mod ready;
mod record;
mod stamp;
#[cfg(test)]
mod start_spec;
#[cfg(test)]
mod start_wiring_spec;
#[cfg(test)]
#[path = "session_launch/steer_trim_spec.rs"]
mod steer_trim_spec;
#[cfg(test)]
#[path = "session_launch/taskrec_trim_spec.rs"]
mod taskrec_trim_spec;
#[cfg(test)]
#[path = "session_launch/taskrec_trim_tests.rs"]
mod taskrec_trim_tests;
#[cfg(test)]
#[allow(
    clippy::cloned_ref_to_slice_refs,
    clippy::needless_range_loop,
    reason = "frozen acceptance bytes, installed unchanged"
)]
mod trimopen_spec;
#[cfg(test)]
mod watch_spec;

pub use crate::board::codex::developer_record_carries;
#[cfg(test)]
use crate::run::pair_judge::{
    RecordedSelection, refuse_recorded_client_conflict, refuse_store_conflict,
    resolve_client_override,
};
use crate::run::pair_judge::{
    SeatOverrideRefusal, different_label_refusal, global_authority, invalid_client_refusal,
    is_labeled_spawned, known_names, recorded_selection,
};
use overrides::{
    SeatOverrideSnapshot, apply_seat_overrides, blocked_seats, create_roster, launch_identity,
    reserved_launch_actor, restore_saved_roster, resume_successor_notes, running_override_refusal,
    validate_seat_overrides,
};
pub(crate) use overrides::{approved_pair, split_profile_client};
#[cfg(test)]
use overrides::{recorded_solo_identity, resolve_spawn_pair, split_seat_override};
pub use plan::{Env, LaunchPlan, Mode, Plan, Starter, is_bound_resume, launch_plan, parse_plan};
use plan::{EnvError, read_env};
pub(crate) use plan::{bound_solo, parse_plan_with_attach, parse_seat_plan};

use crate::spawn::colead_drop;
pub(crate) use caller::{
    Caller, LaunchCaller, LaunchRoute, correlated_seat, is_own, own_uuid, owner_command,
    refuse_lifecycle, seat_actor,
};
#[cfg(test)]
use preflight::check_resume_target;
use preflight::{
    adopt_recorded_config, carries_own_proof, check_blind_continuation, check_bound_resume,
    check_colead_drop, check_fast_rows, check_launch_kind, check_name, check_resumed_roster,
    check_seat_overrides, check_spawned_labels, check_stopped_near_miss, lex_spawned_seats,
    lifecycle_busy, preflight_server, prepare_working_copy, prove_lineage, read_workspace_values,
    resolve_seats, resolve_server, resolve_watchdog_cadences, restamp_running, restore_roster,
    seed_orchestrator_seat,
};
pub(crate) use ready::{
    LaunchTurn, OnHumanPrompt, TurnOutcome, deliver_launch_turn, held, launch_token,
    launch_turn_is_pasted, wait_for_agent_start,
};
#[cfg(test)]
use ready::{Readiness, ReadyRead, Start, await_start, pane_start, settle};
use ready::{chunk_polls, start_agent};
pub use record::{
    ProvenIdentity, SeedOutcome, pane_proven_identity, publish_meta_and_seed_uuid,
    seed_session_uuid,
};
use record::{announce_inherited_goal, document_uuid, meta_document};
use stamp::{
    apply_layout, assert_status_bindings, open_first_chat, stamp_pane, stamp_session, stamp_windows,
};
pub(crate) use stamp::{
    ensure_events_pane, look_of, name_agent_window, rebind_monitor_panes, redress_status_bar,
    stamp_client_session_hook, stamp_lead_pair_policy, stamp_main_pane, stamp_window, status_paths,
    watchdog_enabled_for_session,
};
#[cfg(test)]
use stamp::{
    layout_argvs, lead_pair_policy_argvs, replace_watchdog_registration, window_zero_chat,
};

/// The usage line for the core entry.
pub const USAGE: &str = "Usage: _launch --home <ae-home> --cwd <dir> [--global <cfg>] [--local <cfg>] [--server-kind <kind>] [--server <value>] [--caller-socket <path>] [--attach|--no-attach] [--no-autostart] [--] [--worktree|--copy|--local] [--dir <path>] [--no-attach] [--tmux] [--resume] [--solo] [--setup <name>] [--from <uuid>] [--seat <agent>=<profile>] [--lead <profile>] [--colead <profile>] [use <name>] <session-name>";

/// The public refusal for a launch argv that names no session.
pub const MISSING_NAME: &str = "Error: a session needs a name: ae <name> [...]";

/// The public launch usage line paired with [`MISSING_NAME`].
pub const PUBLIC_USAGE: &str = "Usage: ae <name> [--local|--copy|--worktree] [--dir <path>] [--no-attach] [--tmux] [--resume] [--solo] [--setup <name>] [--from <archive-uuid>] [--seat <agent>=<profile>] [--lead <profile>] [--colead <profile>] [use <agent>]";

/// How long a freshly created pane's shell is given to draw its prompt before
/// anything is pasted.
const SHELL_SETTLE: Duration = Duration::from_millis(300);

/// How many polls the launch prompt's readiness wait takes.
const LAUNCH_READY_POLLS: u32 = 90;

/// How many readiness polls one chunk takes before the pane is read for a
/// human-only prompt.
const READY_CHUNK: u32 = 2;

/// How many chunks the chunked wait takes: the whole launch budget.
const READY_CHUNKS: u32 = LAUNCH_READY_POLLS / READY_CHUNK;

/// How many polls the tool-process wait takes.
const START_POLLS: u32 = 10;

/// How many readings of tmux's forked child that wait takes on top: a pane reads
/// so until its child execs, which a stalling session bus holds up for a second
/// (#267). They spend none of `START_POLLS`, so a tool that never starts costs
/// no more on a host that does not stall, and at most this many polls on one
/// that does.
const FORK_POLLS: u32 = 15;

/// The pause between those polls.
const START_POLL: Duration = Duration::from_millis(100);

/// How long to hold the lifecycle lock for before giving up.
const LIFECYCLE_WAIT: Duration = Duration::from_secs(15);

/// The role state captured by a settings-menu launch row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExpectedState {
    /// No saved or live canonical role seat existed.
    AbsentCanonical,
    /// This exact role identity existed and was stopped.
    StoppedRole { uuid: String },
    /// This exact session name was proven stopped on the invoking server when
    /// the picker row was drawn. The clicker's identity and the deadline are
    /// the whole contribution: the launch's own meta re-read and absence proof
    /// decide everything about the session itself, under the lifecycle lock.
    /// A record that lock no longer holds (the session was ended, or renamed
    /// away and left its helper alias) refuses with "Nothing was resumed." and
    /// creates nothing: the row promised a resume, never a fresh session.
    StoppedSession,
}

/// Re-prove a captured server: it answers with the same pid and start time.
pub(crate) fn prove_server(
    server: &ServerId,
    server_pid: &str,
    server_start: &str,
) -> Result<(), String> {
    let Some(observed) = transport::observe_server_identity(server) else {
        return Err("the invoking tmux server no longer answers".to_owned());
    };
    if observed.pid != server_pid || observed.start != server_start {
        return Err("the invoking tmux server was replaced".to_owned());
    }
    Ok(())
}

/// The fixed clicker and role expectation carried into the launch lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpectedLaunch {
    state: ExpectedState,
    attachment: Attachment,
    deadline: i64,
    #[cfg(debug_assertions)]
    test_pre_lock_marker: bool,
}

/// Who asked for the launch, as the launch re-proves it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Attachment {
    /// A tmux menu click: the server and the exact client that clicked.
    Client {
        server: ServerId,
        server_pid: String,
        server_start: String,
        client: String,
        client_pid: String,
    },
    /// The app's waited child: no client exists to re-prove or to tell, so
    /// the deadline window and the locked role proofs are the whole check.
    Unattended,
}

impl ExpectedLaunch {
    #[allow(clippy::too_many_arguments, reason = "one captured identity tuple")]
    pub(crate) fn new(
        state: ExpectedState,
        server: ServerId,
        server_pid: String,
        server_start: String,
        client: String,
        client_pid: String,
        deadline: i64,
    ) -> Self {
        Self {
            state,
            attachment: Attachment::Client {
                server,
                server_pid,
                server_start,
                client,
                client_pid,
            },
            deadline,
            #[cfg(debug_assertions)]
            test_pre_lock_marker: false,
        }
    }

    /// The expectation of an unattended apply: the role state and the
    /// deadline, with no client to re-prove.
    pub(crate) fn unattended(state: ExpectedState, deadline: i64) -> Self {
        Self {
            state,
            attachment: Attachment::Unattended,
            deadline,
            #[cfg(debug_assertions)]
            test_pre_lock_marker: false,
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn enable_test_pre_lock_marker(&mut self) {
        self.test_pre_lock_marker = true;
    }

    /// Prove that the captured row is still inside its validity window, then
    /// re-prove the server and attachment that selected it. An unattended
    /// apply has no attachment: its window is the whole proof.
    pub(crate) fn check_action(&self, now: i64) -> Result<(), String> {
        let unattended = self.attachment == Attachment::Unattended;
        if now > self.deadline {
            return Err(if unattended {
                "the start request expired"
            } else {
                "the menu action expired"
            }
            .to_owned());
        }
        if now < self.deadline - crate::session_menu::CONFIRM_WINDOW_SECS {
            return Err(if unattended {
                "the start request is stamped in the future"
            } else {
                "the menu action is stamped in the future"
            }
            .to_owned());
        }
        if unattended {
            return Ok(());
        }
        self.check_attachment()
    }

    /// Re-prove only the server and attachment that selected the row.
    ///
    /// Failure reports use this narrower proof: an expired action may tell its
    /// still-attached clicker why it refused, but a forged or replaced client
    /// may never receive a message. An unattended apply has nobody to tell.
    pub(crate) fn check_attachment(&self) -> Result<(), String> {
        let Attachment::Client {
            server,
            server_pid,
            server_start,
            client,
            client_pid,
        } = &self.attachment
        else {
            return Err("an unattended start has no client".to_owned());
        };
        prove_server(server, server_pid, server_start)?;
        let Some(observed) = transport::observe_menu_client(server, client) else {
            return Err("the invoking client is no longer attached".to_owned());
        };
        if observed.pid != *client_pid {
            return Err("the invoking client is a different attachment now".to_owned());
        }
        Ok(())
    }

    const fn is_start(&self) -> bool {
        matches!(self.state, ExpectedState::AbsentCanonical)
    }

    const fn is_resume(&self) -> bool {
        matches!(
            self.state,
            ExpectedState::StoppedRole { .. } | ExpectedState::StoppedSession
        )
    }
}

/// Debug-build synchronization point for lifecycle-lock race tests.
#[doc(hidden)]
pub const TEST_PRE_LOCK_MARKER: &str = ".test-launch-before-lifecycle-lock";

/// The event log's resume-time retention, in lines.
const EVENTS_KEEP: usize = crate::store::EVENTS_KEEP;

/// How many records of open requests and relays a trim holds back from the cut.
const EVENTS_HOLD_MAX: usize = 4000;

/// The `launch-delivery-failed` action: the watchdog and the digest both key
/// on it.
const LAUNCH_FAILED_ACTION: &str = "launch-delivery-failed";

/// The `chat-window-failed` action: a launch or a rename that could not leave
/// the session's chat window running names the failure here.
pub(crate) const CHAT_FAILED_ACTION: &str = "chat-window-failed";

// ---------------------------------------------------------------------------
// entry
// ---------------------------------------------------------------------------

pub(crate) type ApprovedCommand = (
    (
        crate::config::ResolvedCommand,
        crate::launch_cmd::SimpleCommand,
    ),
    Option<Box<crate::run::pair_judge::AccountConflict>>,
);

pub(crate) type Kick<'a> = Option<&'a dyn Fn(&mut dyn Write)>;

/// `_launch …` — create or resume a session for `who`, which came in by
/// `route`.
///
/// # Errors
///
/// Only a failure to write `out` or `err`. Every refusal is an exit code.
pub(crate) fn run(
    tail: &[String],
    who: &LaunchCaller,
    route: LaunchRoute,
    pending: Kick<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_admitted(tail, None, None, None, (who, route, pending), out, err)
}

/// The proved orchestrator seat's audit of a launch it runs (G4).
pub(crate) trait LaunchAudit {
    /// Called once, after every read-only guard on the checked name and before
    /// the lifecycle lock file is written: `session` is the canonical name and
    /// `dir` its state directory. `Err` is the refusal line; the launch then
    /// has written nothing.
    ///
    /// # Errors
    ///
    /// The refusal the launch prints.
    fn before_lock(&mut self, session: &str, dir: &Path) -> Result<(), String>;

    /// Called once, under the session's lifecycle lock and before the
    /// launch's first write: `session` is the locked name, `dir` its state
    /// directory, and `creates` whether this launch makes a new session there.
    /// `Err` is the refusal line; the launch then changes nothing.
    ///
    /// # Errors
    ///
    /// The refusal the launch prints.
    fn locked(
        &mut self,
        session: &str,
        dir: &Path,
        creates: bool,
        choice: Option<&str>,
    ) -> Result<(), String>;

    /// Whether the audited launch is the seat's create form, the one launch
    /// that builds a session out of its roster's own choices.
    fn is_create(&self) -> bool;

    /// Called once the session's record is published, still under the same
    /// lock: `uuid` is the canonical session uuid that record holds.
    fn built(&mut self, uuid: &str);

    /// The reference of the request row [`LaunchAudit::locked`] wrote, which
    /// the target's start row repeats; empty before that row exists.
    fn reference(&self) -> String;
}

/// [`run`] for the proved orchestrator seat: `audit` records the request
/// under the lifecycle lock, which the launch then always takes.
///
/// # Errors
///
/// Only a failure to write `out` or `err`. Every refusal is an exit code.
pub(crate) fn run_audited(
    tail: &[String],
    audit: &mut dyn LaunchAudit,
    who: &LaunchCaller,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_with_expected(
        tail,
        None,
        None,
        Some(audit),
        (who, LaunchRoute::Dispatch),
        out,
        err,
    )
}

/// Whether a served `_launch` tail carries exactly the bound resume as its
/// user words ([`is_bound_resume`]); a tail whose preamble does not parse is
/// not one.
#[must_use]
pub fn serves_bound_resume(tail: &[String]) -> bool {
    read_env(tail).is_ok_and(|(_, user)| is_bound_resume(&user))
}

/// Settings-only entry into the same launch owner with a locked expectation,
/// for `who`, which came in by `route`.
pub(crate) fn run_expected(
    preamble: &crate::entry::Preamble,
    user: &[String],
    expected: &ExpectedLaunch,
    (who, route): (&LaunchCaller, LaunchRoute),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let argv = expected_launch_argv(preamble, user, expected);
    run_with_expected(
        &argv[1..],
        Some(expected),
        None,
        None,
        (who, route),
        out,
        err,
    )
}

/// One restored session: the ordinary launch owner, told the saved facts the
/// scan judged by so it can re-check them under the lifecycle lock. Both bare
/// `ae` and the owner's login job restore from outside tmux.
pub(crate) fn run_restore(
    preamble: &crate::entry::Preamble,
    name: &str,
    attempt: &crate::restore::Attempt,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let user = [name.to_owned(), "--no-attach".to_owned()];
    let argv = preamble.launch_argv(&user);
    run_with_expected(
        &argv[1..],
        None,
        Some(attempt),
        None,
        (&LaunchCaller::Outside, LaunchRoute::Restore),
        out,
        err,
    )
}

fn expected_launch_argv(
    preamble: &crate::entry::Preamble,
    user: &[String],
    expected: &ExpectedLaunch,
) -> Vec<String> {
    #[cfg(not(debug_assertions))]
    let _ = expected;
    let argv = preamble.launch_argv(user);
    #[cfg(debug_assertions)]
    let argv = {
        let mut argv = argv;
        if expected.test_pre_lock_marker
            && let Some(separator) = argv.iter().position(|word| word == "--")
        {
            argv.insert(separator, "--test-pre-lock-marker".to_owned());
        }
        argv
    };
    argv
}

fn run_with_expected(
    tail: &[String],
    expected: Option<&ExpectedLaunch>,
    restore: Option<&crate::restore::Attempt>,
    audit: Option<&mut dyn LaunchAudit>,
    (who, route): (&LaunchCaller, LaunchRoute),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_admitted(tail, expected, restore, audit, (who, route, None), out, err)
}

fn run_admitted(
    tail: &[String],
    expected: Option<&ExpectedLaunch>,
    restore: Option<&crate::restore::Attempt>,
    audit: Option<&mut dyn LaunchAudit>,
    (who, route, pending): (&LaunchCaller, LaunchRoute, Kick<'_>),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let (mut env, args) = match read_env(tail) {
        Ok(pair) => pair,
        Err(EnvError::OffendingWord(word)) => {
            writeln!(err, "ae: {USAGE}")?;
            writeln!(err, "ae: offending word: {word}")?;
            return Ok(EXIT_USAGE);
        }
        Err(EnvError::Refused(why)) => {
            writeln!(err, "{why}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let plan = match parse_plan(&args) {
        Ok(plan) => plan,
        // EXIT_USAGE, not EXIT_FAILED: every refusal `parse_plan` makes is a
        // caller who asked wrong — an unknown flag, `use` with no agent name, a
        // second `--from` — and the crate's exit contract keeps 2 ("you asked
        // wrong") distinct from 1 ("it went wrong") precisely so a script can
        // tell them apart. The same holds for an unknown top-level option:
        // `ae --frobnicate` reaches the launch grammar as the first parser
        // that defines a flag set, so answering 1 there would make the rule
        // unsatisfiable through the public binary.
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if plan.name.is_none() {
        writeln!(err, "{MISSING_NAME}")?;
        writeln!(err, "{PUBLIC_USAGE}")?;
        return Ok(EXIT_USAGE);
    }
    if let Some(path) = plan.dir.as_deref() {
        let Some(origin) = canonical_directory(Path::new(path)) else {
            writeln!(
                err,
                "Error: --dir path '{path}' does not exist or is not a directory."
            )?;
            return Ok(EXIT_FAILED);
        };
        env.local = crate::doors::local_config(&origin, env.global.as_deref());
        env.cwd = origin;
    }
    if let Some(attach) = plan.attach {
        env.attach = attach;
    }
    let caller = Caller {
        who,
        route,
        words: &args,
    };
    let source = (caller, pending);
    launch(
        &env, &plan, None, expected, restore, audit, source, out, err,
    )
}

/// The facts a `compact` relaunch carries across the boundary.
pub struct Relaunch<'a> {
    /// The ae home the child's state lives under.
    pub home: &'a Path,
    /// The child's session name.
    pub name: &'a str,
    /// Its working-copy mode, as the frozen tuple recorded it.
    pub mode: &'a str,
    /// The directory the child runs in — the source's recorded origin.
    pub origin: &'a str,
    /// The global config the source session recorded, or empty.
    pub config: &'a str,
    /// The archive the child inherits.
    pub uuid: &'a str,
    /// The `--from` proof compact took at the boundary, `\t`-separated.
    pub proof: &'a str,
    /// `main=<name> workers=<a,b|->` — the roster the freeze resolved.
    pub roster: &'a str,
    /// The recorded tmux server, so the child lands where its parent was.
    pub server_kind: &'a str,
    /// That server's value.
    pub server_value: &'a str,
}

/// Start the child of a `compact`, in this process.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub fn relaunch(
    plan: &Relaunch<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let env = Env {
        home: plan.home.to_path_buf(),
        cwd: PathBuf::from(plan.origin),
        global: (!plan.config.is_empty()).then(|| PathBuf::from(plan.config)),
        local: {
            let candidate = Path::new(plan.origin).join(".ae").join("config");
            node_exists(&candidate).then_some(candidate)
        },
        server_kind: plan.server_kind.to_owned(),
        server_value: plan.server_value.to_owned(),
        caller_server: None,
        inside_tmux: false,
        attach: false,
        // A relaunch IS a launch (compact's child), so Telegram autostart is
        // decided exactly as it is for one typed by hand.
        no_autostart: false,
        starter: Starter::Caller,
        test_pre_lock_marker: None,
        core: None,
        core_version: None,
    };
    let (main, workers) = split_frozen_roster(plan.roster);
    let launch_plan = Plan {
        mode: Mode::parse(plan.mode),
        name: Some(plan.name.to_owned()),
        main,
        setup: None,
        from: Some(plan.uuid.to_owned()),
        workers,
        seat_profiles: Vec::new(),
        dir: None,
        attach: None,
        tmux: false,
        resume: false,
        expect_uuid: None,
        yes: None,
    };
    // The pane that asked for the reboot ended with the session it rebooted:
    // the child's start names ae's reboot and the archive it inherits.
    let who = LaunchCaller::Reboot {
        archive: plan.uuid.to_owned(),
    };
    let caller = Caller {
        who: &who,
        route: LaunchRoute::Reboot,
        words: &[],
    };
    launch(
        &env,
        &launch_plan,
        Some(plan.proof),
        None,
        None,
        None,
        (caller, None),
        out,
        err,
    )
}

/// Split `main=<name> workers=<a,b|->` into its two overrides.
fn split_frozen_roster(roster: &str) -> (Option<String>, Option<String>) {
    let Some(rest) = roster.strip_prefix("main=") else {
        return (None, None);
    };
    let (main, workers) = match rest.split_once(" workers=") {
        Some((main, workers)) => (main, workers),
        None => (rest, "-"),
    };
    if main.is_empty() {
        return (None, None);
    }
    let workers = if workers == "-" { "" } else { workers };
    (Some(main.to_owned()), Some(workers.to_owned()))
}

/// The floor refusal a launch of `session` on `server` must print, or `None`
/// when the launch may proceed.
///
/// THE ONE GATE, so the public path (which can run ae init) and the
/// `_launch` entry (which migrates a resumable session's meta) refuse in the
/// same place with the same words, each BEFORE its own first write.
///
/// A session that is already RUNNING is exempt: it was created by a tmux that
/// cleared whatever floor stood then, reattaching to it writes nothing, and
/// refusing would strand the agents inside it with no way to reach them.
#[must_use]
pub(crate) fn floor_refusal(server: &ServerId, session: &str) -> Option<String> {
    if !session.is_empty() && transport::session_exists(server, session) {
        return None;
    }
    let probe = transport::observe_tmux_floor(server);
    (!probe.clears_floor()).then(|| crate::tmux_floor::refusal("launch", &probe, server))
}

/// The tmux server a saved session's record names, as a launch probes it.
#[derive(Debug, PartialEq, Eq)]
struct RecordedServer {
    server: ServerId,
    /// A pre-pair record with no server rows: it is probed on the historical
    /// default server, and nothing there may be assumed to be ours.
    legacy: bool,
}

impl RecordedServer {
    /// `None` for a record whose server rows do not name exactly one server.
    fn of(selector: ServerSelector) -> Option<Self> {
        match selector {
            ServerSelector::Positive(selector) => Some(Self {
                server: ServerId::Selected(selector),
                legacy: false,
            }),
            ServerSelector::Missing => Some(Self {
                server: crate::doors::historical_server(),
                legacy: true,
            }),
            ServerSelector::Ambiguous => None,
        }
    }
}

/// Where a saved session stands on its recorded server, and so which server a
/// launch of it uses.
#[derive(Debug, PartialEq, Eq)]
enum Placement {
    /// Still running there: reattach, never rebuild.
    Running,
    /// Proved absent there: rebuild on the destination.
    Stopped(Destination),
    /// Neither proved: refuse, never assume absent.
    Unproven,
}

/// The server a stopped session is rebuilt on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    /// The recorded server: an in-place resume (the picker's or settings'
    /// captured Resume, or a crash restore) lands where it was.
    Recorded,
    /// The server this launch was asked on: an ordinary resume re-pairs there,
    /// and a legacy record has no server of its own to return to.
    Proposed,
}

/// What placing a saved session needs besides its record: the server this
/// launch was asked on, whether the launch resumes in place, whether it may
/// only start a stopped session (the bound resume and every audited launch),
/// and the crash restore it serves, if any.
#[derive(Clone, Copy)]
struct Placing<'a> {
    proposed: &'a ServerId,
    in_place: bool,
    stopped_only: bool,
    restore: Option<&'a crate::restore::Attempt>,
}

/// Decide a saved session's [`Placement`] from the absence probe of its
/// recorded server.
fn placement(probe: &tmux::StopProbe, in_place: bool, legacy: bool) -> Placement {
    match probe {
        tmux::StopProbe::Present => Placement::Running,
        tmux::StopProbe::Absent if in_place && !legacy => Placement::Stopped(Destination::Recorded),
        tmux::StopProbe::Absent => Placement::Stopped(Destination::Proposed),
        tmux::StopProbe::Unknown => Placement::Unproven,
    }
}

/// The refusal of a launch whose recorded server answered neither way. A crash
/// restore skips a positively recorded session instead; a legacy one refuses
/// even there.
fn refuse_unproven(
    restore: Option<&crate::restore::Attempt>,
    recorded: &RecordedServer,
    session: &str,
    why: Option<String>,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    if !recorded.legacy
        && let Some(attempt) = restore
    {
        attempt.skip(crate::restore::unproven(why.as_deref()));
        return Ok(0);
    }
    if recorded.legacy {
        writeln!(
            err,
            "Error: cannot verify whether legacy tmux session '{session}' is absent on the historical default server. Metadata was not changed."
        )?;
    } else {
        writeln!(
            err,
            "Error: cannot verify whether tmux session '{session}' is absent on its recorded server. Metadata was not changed."
        )?;
    }
    if let Some(why) = why {
        writeln!(err, "       {why}")?;
    }
    Ok(EXIT_FAILED)
}

/// A watchdog cadence in seconds, META-WINS: the session's recorded row on a
/// resume, else the configured value, else `default`. `configured` runs only
/// when nothing is recorded, so a resume never reads, nor refuses on, the
/// current config's value. Whichever wins must be unsigned seconds; `Err`
/// carries the offending text, the configured read's own included.
fn recorded_wins_seconds(
    recorded: Option<String>,
    configured: impl FnOnce() -> Result<Option<String>, String>,
    default: u64,
) -> Result<String, String> {
    let configured = if recorded.is_none() {
        configured()?
    } else {
        None
    };
    let value = recorded
        .or(configured)
        .unwrap_or_else(|| default.to_string());
    if value.parse::<u64>().is_err() {
        return Err(value);
    }
    Ok(value)
}

/// The note an unknown configured `copy` earns, or `None` when it is unset or
/// names a mode. The launch still uses local.
fn unknown_copy_note(configured: &str) -> Option<String> {
    (!configured.is_empty() && Mode::parse_config(configured).is_none()).then(|| {
        format!(
            "Note: [workspace] copy = \"{configured}\" is not a working-copy mode; \
             use local, worktree (or git) or full. The launch uses local."
        )
    })
}

/// A launch's working-copy mode: the flag, then the recorded one, then the
/// configured `copy`, then local.
fn launch_mode(flag: Option<Mode>, recorded: Option<Mode>, configured: &str) -> Mode {
    flag.or(recorded)
        .unwrap_or_else(|| Mode::parse_config(configured).unwrap_or(Mode::Local))
}

/// Whether the chat opens as the session's first window, and the reason for
/// the one note a malformed `[workspace] chat` earns. A meta agent's session
/// and the orchestrator seat never open it, and then the setting is not read
/// at all: `read` runs only when neither suppresses it. A malformed setting
/// opens the chat, as when it is unset.
fn chat_opens(
    meta_agent: bool,
    orchestrator_seat: bool,
    read: impl FnOnce() -> config::ChatWindow,
) -> (bool, Option<String>) {
    if meta_agent || orchestrator_seat {
        return (false, None);
    }
    match read() {
        config::ChatWindow::On | config::ChatWindow::App => (true, None),
        config::ChatWindow::Off => (false, None),
        config::ChatWindow::Unusable(why) => (true, Some(why)),
    }
}

/// A session's layout. META-WINS on resume: a non-empty recorded layout was
/// pinned at launch, so a config flip applies to NEW sessions only, mirroring
/// agent identity. Otherwise the configured one, and `vertical` when none is.
fn session_layout(configured: String, saved: Option<String>) -> String {
    saved.filter(|value| !value.is_empty()).unwrap_or_else(|| {
        if configured.is_empty() {
            "vertical".to_owned()
        } else {
            configured
        }
    })
}

/// Why a crash restore skips once the lifecycle lock is decided. Without the
/// lock (a restore takes it only over a record it saw) or without the record,
/// the record was gone before the lock: that reason, and the guard is never
/// asked. Otherwise the guard's own verdict, read afresh under the lock.
fn restore_skip(
    held: bool,
    meta_present: bool,
    guard: impl FnOnce() -> Option<&'static str>,
) -> Option<&'static str> {
    if !held || !meta_present {
        return Some("saved record gone before the lifecycle lock");
    }
    guard()
}

/// `?` for a launch step: a step that refused has already written its own
/// diagnostic, so the launch ends with the exit code it returned.
macro_rules! step {
    ($step:expr) => {
        match $step? {
            ControlFlow::Continue(value) => value,
            ControlFlow::Break(code) => return Ok(code),
        }
    };
}

/// Ask only on a proved absence and before taking the lifecycle lock.
pub(crate) fn ensure_config(
    path: &Path,
    interactive: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<ControlFlow<u8>> {
    if !matches!(
        crate::store::source_presence(path),
        crate::store::SourcePresence::Absent
    ) {
        return Ok(ControlFlow::Continue(()));
    }
    if !interactive || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        writeln!(err, "No config yet. Run: ae init")?;
        writeln!(
            err,
            "For scripts, ae init --yes lets agents act without asking. Use ae init --yes --ask-first for tool approvals."
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    writeln!(
        out,
        "No config yet. Answer the questions of ae init to start your session."
    )?;
    match crate::init::first_start(path, out, err)? {
        0 => Ok(ControlFlow::Continue(())),
        code => Ok(ControlFlow::Break(code)),
    }
}

/// A session's resolved shape, once every refusal has passed.
struct Session {
    name: String,
    mode: Mode,
    work_dir: PathBuf,
    origin: PathBuf,
    layout: String,
    /// What this session is drawn in, and whether it is drawn at all —
    /// `[workspace]`'s `palette`, `icons`, `theme` and `motion`.
    look: crate::theme::Look,
    /// Whether the chat opens as the session's first window — `[workspace]
    /// chat`, never for the orchestrator's own session.
    chat: bool,
    resuming: bool,
    /// Whether THIS attempt created the session directory — the ownership fact
    /// the rollback keys on, recorded at the `mkdir` and never derived from
    /// `resuming`.
    dir_created: bool,
}

#[allow(
    clippy::too_many_lines,
    reason = "the frozen order, kept in one place: every step is called here in order, and the \
              lifecycle lock, the expected-launch proofs and the reattach stay inline where the \
              source-order unit pins read them"
)]
#[allow(
    clippy::too_many_arguments,
    reason = "each caller's optional proof (expected, restore, the seat's audit) is its own word, \
              and so is the caller the entry observed"
)]
fn launch(
    env: &Env,
    plan: &Plan,
    expected_proof: Option<&str>,
    expected_launch: Option<&ExpectedLaunch>,
    restore: Option<&crate::restore::Attempt>,
    mut audit: Option<&mut dyn LaunchAudit>,
    (caller, pending): (Caller<'_>, Kick<'_>),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let sessions = env.sessions();
    let worktrees = env.worktrees();

    // ---- the name, and the guards that must precede every side effect ----
    let session = step!(check_name(
        env,
        plan,
        expected_launch,
        restore.is_some(),
        err
    ));
    let request = plan.name_request(caller.who, caller.route);
    step!(preflight::check_spelling(&env.home, &session, request, err));
    let dir = sessions.join(&session);
    let work_root = worktrees.join(&session);

    let proposed_server = env.server();
    let expected_resume = expected_launch.is_some_and(ExpectedLaunch::is_resume);
    // A bound resume is in place like the picker's: it resumes exactly the
    // recorded session, on its recorded server.
    let bound_uuid = plan.expect_uuid.as_deref();
    let placing = Placing {
        proposed: &proposed_server,
        in_place: expected_resume || restore.is_some() || bound_uuid.is_some(),
        stopped_only: bound_uuid.is_some() || audit.is_some(),
        restore,
    };
    let settings_start = expected_launch.is_some_and(ExpectedLaunch::is_start);
    let preflight_meta_present = step!(check_launch_kind(
        &session,
        &dir,
        expected_launch,
        restore,
        plan.resume,
        expected_resume,
        settings_start,
        err
    ));
    // A `--solo` continuation of a client prompt needs the record this launch
    // saw: refused here, before the floor, the lock and every caller branch.
    step!(check_blind_continuation(
        plan,
        &session,
        preflight_meta_present,
        err
    ));

    // ---- THE tmux FLOOR, before the first thing this launch would write ----
    // AHEAD of the lifecycle lock, migration chain and config questions. A resume
    // first takes a read-only look at its recorded server so the floor is asked
    // of the server this attempt will actually use; the decision is repeated
    // under the lifecycle lock below before anything acts on it.
    let floor_server = step!(preflight_server(
        &dir,
        &session,
        placing,
        preflight_meta_present,
        err
    ));
    let running_preflight =
        preflight_meta_present && transport::session_exists(&floor_server, &session);
    if let Some(refusal) = floor_refusal(&floor_server, &session) {
        write!(err, "{refusal}")?;
        return Ok(crate::tmux_floor::EXIT_REFUSED);
    }
    step!(check_stopped_near_miss(
        &session,
        plan.resume || carries_own_proof(expected_launch, restore),
        preflight_meta_present,
        running_preflight,
        err
    ));
    if !running_preflight && let Some(global) = &env.global {
        // The picker, recovery, orchestrator and restore collect the launch output.
        let interactive = restore.is_none()
            && expected_launch.is_none()
            && audit.is_none()
            && env.starter != Starter::Autostart;
        step!(ensure_config(global, interactive, out, err));
    }
    // The recorded seat authority precedes the roster check.
    let spawned_labels = step!(check_spawned_labels(
        plan,
        &dir,
        preflight_meta_present,
        running_preflight,
        err
    ));
    // The dispatcher's audited create leaves the standing vendor block of an
    // override to its under-lock roster judge, which names every refused seat.
    let judge_blocks = !audit.as_deref().is_some_and(LaunchAudit::is_create);
    let mut seat_overrides = if plan.setup.is_some() {
        None
    } else {
        step!(check_seat_overrides(
            env,
            plan,
            &dir,
            preflight_meta_present,
            running_preflight,
            judge_blocks,
            err
        ))
    };
    if plan.setup.is_none()
        && let Some(kick) = pending
    {
        kick(err);
    }
    // `--solo` on a recorded session with a colead drops it: proved and asked
    // here, before the lifecycle lock, so no prompt is held under it, and only
    // after the profile flags passed their first judgment, so an invalid one
    // refuses before any prompt. Only the typed `ae <name> --solo` of a human
    // reaches it.
    let direct = audit.is_none()
        && expected_launch.is_none()
        && restore.is_none()
        && caller.route == LaunchRoute::Entry;
    let colead_drop = step!(check_colead_drop(
        plan,
        &dir,
        preflight_meta_present,
        running_preflight,
        (&caller, direct),
        (&mut *out, &mut *err)
    ));

    // The seat's read-only preflight on the checked name: a refusal here has
    // written nothing, not even the lifecycle lock file.
    if let Some(audit) = audit.as_deref_mut()
        && let Err(line) = audit.before_lock(&session, &dir)
    {
        writeln!(err, "{line}")?;
        return Ok(EXIT_FAILED);
    }

    #[cfg(debug_assertions)]
    if let Some(marker) = &env.test_pre_lock_marker {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(env.home.join(marker));
    }

    // Settings Start owns the canonical name lock before its raw-role census
    // or canonical saved/live absence proof. Expected Resume owns the exact
    // captured target lock even though preflight saw its state. The read-only
    // preflight above exists only to place the tmux floor before this lock-file
    // write; every expected fact is re-read while the lock is held.
    // The seat's audited launch always holds it, so its request names the
    // locked target, and so does an agent seat's, so its guard does.
    // The autostart always takes the lock below, a cold state root included,
    // whose sessions root does not exist yet: create it first, as a new
    // session's build does before its own lock.
    if env.starter == Starter::Autostart
        && let Err(why) = std::fs::create_dir_all(&sessions)
    {
        writeln!(
            err,
            "Error: could not create {} ({why})",
            sessions.display()
        )?;
        return Ok(EXIT_FAILED);
    }
    let mut lifecycle = if plan.setup.is_some() {
        Some(step!(lock_fresh(&sessions, &session, err)))
    } else if session == "setups"
        || settings_start
        || expected_resume
        || env.starter == Starter::Autostart
        || bound_uuid.is_some()
        || preflight_meta_present
        || colead_drop.is_some()
        || audit.is_some()
        || matches!(caller.who, LaunchCaller::Seat(_))
        || crate::lifecycle::aliases::target(&dir).is_some()
    {
        let Ok(held) = crate::store::lock(
            &sessions.join(format!(".lifecycle.{session}.lock")),
            LIFECYCLE_WAIT,
        ) else {
            return Ok(lifecycle_busy(&session, settings_start, err)?);
        };
        Some(held)
    } else {
        None
    };
    if lifecycle.is_some() {
        step!(preflight::check_spelling(&env.home, &session, request, err));
    }
    if session == "setups" && !preflight::recorded_setup(&dir) {
        writeln!(
            err,
            "The session record for setups changed. Nothing was launched."
        )?;
        return Ok(EXIT_FAILED);
    }
    // Keep the origin of the mode. Only a recipe's implicit worktree must
    // refuse the ordinary full-copy fallback if Git disappears after selection.
    let mut require_git = false;
    let mut selected;
    let mut choice = None;
    let plan = if let Some(key) = &plan.setup {
        if node_exists(&dir)
            || node_exists(&work_root)
            || transport::session_exists(&proposed_server, &session)
        {
            writeln!(
                err,
                "Error: '{session}' already exists or is an alias. Choose a new name for --setup."
            )?;
            return Ok(EXIT_FAILED);
        }
        selected = plan.clone();
        match overrides::select_setup(env, &mut selected, &dir, key) {
            Ok((held, line)) => {
                require_git = plan.mode.is_none() && selected.mode == Some(Mode::Git);
                choice = Some(line);
                seat_overrides = Some(held);
            }
            Err(why) => {
                writeln!(err, "Error: setup {key}: {why}")?;
                return Ok(EXIT_FAILED);
            }
        }
        &selected
    } else {
        plan
    };
    // Login alone honours a deliberate orchestrator stop. Read under the
    // autostart lock, before any reclaim, migration or launch can hide it.
    if matches!(caller.who, LaunchCaller::Login(_)) && node_exists(&dir.join(crate::store::META)) {
        use crate::restore::Ledger;
        use crate::tmux::Evidence;
        let launched = match crate::store::open(&dir).launch_attempt() {
            Evidence::At(at) => at,
            Evidence::Silent => 0,
            Evidence::Unreadable => return Ok(EXIT_FAILED),
        };
        let read = crate::session::SessionRead::open(&dir).ok();
        match crate::restore::ledger(read.as_ref(), launched) {
            Ledger::Stopped => return Ok(0),
            Ledger::Damaged => return Ok(EXIT_FAILED),
            Ledger::Clear => {}
        }
    }
    // The bound resume's whole proof, under the lock and before the alias
    // reclaim, the migration, the seed, a worktree or tmux: the record is this
    // uuid's, has a server, and is provably stopped there.
    if let Some(uuid) = bound_uuid {
        step!(check_bound_resume(&dir, &session, uuid, err));
    }
    // The seat guard, on the locked name and before the alias reclaim and every
    // other write: an ordinary agent seat runs no launch form on another
    // session, the attach to a running one included.
    if let LaunchCaller::Seat(seat) = caller.who
        && !caller::is_own(&dir, seat)
    {
        let typed = plan.name.as_deref().unwrap_or(&session);
        return Ok(caller::refuse(
            &sessions, &session, &dir, typed, seat, caller, err,
        )?);
    }
    if let Some(held) = &seat_overrides {
        let mut bytes = None;
        for row in &held.overrides {
            if row.successor_of.is_none()
                && let Some(proof) = &row.decided_on
            {
                let now = bytes.get_or_insert_with(|| meta::read_bytes(&dir).unwrap_or_default());
                if !proof.holds_in(now) {
                    writeln!(
                        err,
                        "Error: session '{session}' seat '{}' changed. Retry the launch.",
                        row.agent
                    )?;
                    return Ok(EXIT_FAILED);
                }
            }
        }
    }
    // The drop itself, under the lock and on the incarnation the human was
    // asked about. A colead that is gone leaves an ordinary solo launch, whose
    // seat overrides are judged again on the record the drop left.
    if let Some(armed) = colead_drop.as_ref() {
        // The lock is a condition of the lock-taking `if` above and a
        // parameter of `execute`: without it nothing is dropped.
        let Some(held) = lifecycle.as_ref() else {
            writeln!(
                err,
                "Error: dropping the colead of '{session}' needs the lifecycle lock, which this launch did not take. Nothing was dropped."
            )?;
            return Ok(EXIT_FAILED);
        };
        // The record may have changed while the human answered. Check under
        // the lock before the drop can retire a seat or rewrite the roster.
        step!(preflight::check_copy_request(
            &dir, &session, plan.mode, err
        ));
        let request = colead_drop::Request {
            dir: &dir,
            session: &session,
            yes: plan.yes.as_deref(),
            now: crate::time::Timestamp::now(),
            human: true,
            bare: plan.is_bare_solo(),
        };
        let code = colead_drop::execute(&request, armed, held, out, err)?;
        if code != 0 {
            return Ok(code);
        }
        seat_overrides = step!(check_seat_overrides(
            env,
            plan,
            &dir,
            preflight_meta_present,
            running_preflight,
            judge_blocks,
            err
        ));
    }
    // The seat's request, before the first write: a launch on an alias name
    // reclaims it, so it creates as surely as one on a name with no record.
    // The roster a new seat create resolves is judged here, and carried to the
    // build below, so the seats judged are the seats started. A config or a
    // roster that does not resolve refuses here with the launch's own line.
    let mut judged_roster: Option<(IdentityConfig, Vec<Seat>)> = None;
    if let Some(audit) = audit.as_deref_mut() {
        let alias = crate::lifecycle::aliases::target(&dir).is_some();
        let creates = alias || !node_exists(&dir.join(crate::store::META));
        // The seat's create judges the roster's own choices against the scopes
        // their vendors refused, as a seat override is judged, and names every
        // blocked seat before it records a request or writes anything. An alias
        // keeps its own refusal, and an ordinary launch is not audited: it keeps
        // launching on whatever its roster says.
        if creates && !alias && audit.is_create() {
            let (cfg, seats) = match create_roster(env, plan, seat_overrides.as_ref()) {
                Ok(resolved) => resolved,
                Err(refusal) => {
                    writeln!(err, "{refusal}")?;
                    return Ok(EXIT_FAILED);
                }
            };
            if let Some(why) = blocked_seats(
                &cfg,
                &seats,
                seat_overrides.as_ref(),
                &env.home,
                crate::time::Timestamp::now().epoch(),
            ) {
                writeln!(err, "ae: create REFUSED — {why}. Nothing was changed.")?;
                return Ok(EXIT_FAILED);
            }
            judged_roster = Some((cfg, seats));
        }
        if let Err(line) = audit.locked(&session, &dir, creates, choice.as_deref()) {
            writeln!(err, "{line}")?;
            return Ok(EXIT_FAILED);
        }
    }
    if let Some(line) = choice {
        writeln!(
            err,
            "{line} because this is the first admitted choice in spawn order within the requested seats."
        )?;
    }
    // Start, audit and autostart decide under the lock and may reuse a name.
    // A typed launch that saw a record already chose resume. A restore chose
    // it at the fleet scan, so even an alias present at preflight must stay.
    let preflight_resume = preflight_meta_present
        && expected_launch.is_none()
        && audit.is_none()
        && env.starter != Starter::Autostart;
    let resume_alias = (expected_resume || restore.is_some() || preflight_resume)
        && crate::lifecycle::aliases::target(&dir).is_some();
    if lifecycle.is_some() && !resume_alias {
        step!(reclaim_launch_alias(&dir, err));
    }
    // The alias holds no record of its own. Never probe its target, even
    // for the restore guard: a missing record makes the restore skip.
    let meta_present =
        if expected_launch.is_some() || audit.is_some() || env.starter == Starter::Autostart {
            !resume_alias && node_exists(&dir.join(crate::store::META))
        } else {
            !resume_alias && preflight_meta_present
        };
    if let Some(attempt) = restore
        && let Some(why) = restore_skip(lifecycle.is_some(), meta_present, || {
            attempt.guard.refuse(&dir)
        })
    {
        attempt.skip(why);
        return Ok(0);
    }
    if resume_alias || (expected_resume && !meta_present) {
        writeln!(
            err,
            "Error: session '{session}' disappeared while Resume waited for its lifecycle lock. Nothing was resumed."
        )?;
        return Ok(EXIT_FAILED);
    }

    if let Some(expected) = expected_launch {
        if let Err(why) = expected.check_action(crate::time::Timestamp::now().epoch()) {
            writeln!(err, "Error: {why}; menu action refused.")?;
            return Ok(EXIT_FAILED);
        }
        match &expected.state {
            ExpectedState::AbsentCanonical => {
                if let Err(why) =
                    crate::settings_menu::prove_absent_start(&env.home, &proposed_server)
                {
                    writeln!(err, "Error: {why}. Nothing was started.")?;
                    return Ok(EXIT_FAILED);
                }
            }
            ExpectedState::StoppedRole { uuid } => {
                match crate::settings_menu::prove_stopped_role(&env.home, &session, uuid) {
                    Ok(_) => {}
                    Err(why) => {
                        writeln!(err, "Error: {why}. Nothing was resumed.")?;
                        return Ok(EXIT_FAILED);
                    }
                }
                if let LaunchCaller::Automatic { input, .. } = caller.who
                    && let Err(why) = crate::orchestrator::idle::still_wanted(
                        &dir,
                        env.global.as_deref(),
                        uuid,
                        input,
                    )
                {
                    writeln!(err, "Error: {why}. Nothing was resumed.")?;
                    return Ok(EXIT_FAILED);
                }
                if let LaunchCaller::Restart {
                    retire: Some(line), ..
                }
                | LaunchCaller::Automatic {
                    retire: Some(line), ..
                } = caller.who
                    && let Err(why) = crate::run::retire_strict(&dir, line)
                {
                    writeln!(err, "Error: {why}. Nothing was resumed.")?;
                    return Ok(EXIT_FAILED);
                }
            }
            // The picker's row: the session's own record and its absence on the
            // recorded server are re-read below, under the lifecycle lock, by
            // the same code every resume crosses. Nothing extra to prove here.
            ExpectedState::StoppedSession => {}
        }
    }

    let mut env = env.clone();
    let running_server = step!(resolve_server(
        &mut env,
        plan,
        &dir,
        &session,
        placing,
        meta_present,
        err
    ));

    let orchestrator_config = env.home.join(crate::orchestrator::CONFIG_FILE);
    let seeds_orchestrator_config = session == crate::orchestrator::ORCHESTRATOR_SESSION
        && env.local.as_deref() == Some(orchestrator_config.as_path());

    let orchestrator_seat = step!(adopt_recorded_config(
        &mut env,
        &dir,
        &session,
        meta_present,
        seat_overrides.is_some(),
        err
    ));
    // ---- explicit lineage, proved before anything is created ----
    let mut parent: Option<FromProof> = None;
    if let Some(uuid) = &plan.from {
        parent = Some(step!(prove_lineage(
            &env.home.join("archive"),
            uuid,
            expected_proof,
            || {
                transport::session_exists(&proposed_server, &session)
                    || dir_exists(&dir)
                    || dir_exists(&work_root)
            },
            &session,
            err
        )));
    }

    // ---- a session that is already running is reattached, never rebuilt ----
    if let Some(server) = running_server {
        let Some(observed) = transport::observe_agents(&server, &session) else {
            writeln!(
                err,
                "Error: tmux session '{session}' exists but is not an ae session."
            )?;
            return Ok(EXIT_FAILED);
        };
        restamp_running(&server, &env, &dir, &session, &observed);
        if !env.no_autostart
            && lifecycle.is_some()
            && crate::watchdog_lifecycle::unstamped(&observed)
        {
            crate::watchdog_lifecycle::repair(&server, &session, &dir, err);
        }
        // The guard protects only the resume decision and its verification.
        // Attaching may block for the client's whole lifetime; holding the
        // guard across it would make stop/end refuse while the user is there.
        drop(lifecycle.take());
        crate::autoupgrade::schedule();
        if !env.attach {
            writeln!(
                out,
                "Session '{session}' is running. Attach with: {}",
                attach_hint(&server, &session)
            )?;
            return Ok(0);
        }
        return Ok(attach(&server, &env, &session, out)?);
    }

    if seeds_orchestrator_config {
        step!(seed_orchestrator_seat(&env, &orchestrator_config, err));
    }

    // ---- config, roster, workspace values ----
    // A new seat create builds from the config and seats it judged before the
    // request; any other launch reads its config here.
    let (mut cfg, judged_seats) = match judged_roster {
        Some((cfg, seats)) => (cfg, Some(seats)),
        None => match launch_identity(&env, seat_overrides.as_ref(), false) {
            Ok(cfg) => (cfg, None),
            Err(why) => {
                writeln!(err, "{why}")?;
                return Ok(EXIT_FAILED);
            }
        },
    };
    let values = read_workspace_values(&env);
    let cadences = step!(resolve_watchdog_cadences(
        &env,
        meta_present.then_some(dir.as_path()),
        &values.quota,
        err
    ));

    let home = crate::doors::home();
    let mut seats = match judged_seats {
        Some(seats) => seats,
        None => step!(resolve_seats(&mut cfg, plan, home.as_deref(), err)),
    };

    // ---- the mode: flag, then the recorded one, then config, then local ----
    let recorded_mode = if plan.mode.is_none() && meta_present {
        meta_value(&dir, "mode").as_deref().and_then(Mode::parse)
    } else {
        None
    };
    let mode = launch_mode(plan.mode, recorded_mode, &values.copy);
    if plan.mode.is_none()
        && recorded_mode.is_none()
        && let Some(note) = unknown_copy_note(&values.copy)
    {
        writeln!(err, "{note}")?;
    }

    // ---- the working copy ----
    // The session document is the ONE resume discriminator. A worktree path is
    // not identity: rename deliberately leaves it under the old name, and an
    // unrelated directory under the new name must never turn a fresh launch
    // into a resume.
    let resuming = meta_present;
    if resuming {
        step!(check_resumed_roster(&dir, &session, &cfg, err));
    } else {
        step!(check_fast_rows(&seats, seat_overrides.as_ref(), err));
    }
    let copy = step!(prepare_working_copy(
        &env.cwd,
        &work_root,
        &session,
        (mode, require_git),
        resuming.then_some(dir.as_path()),
        out,
        err
    ));

    step!(restore_roster(
        resuming.then_some(dir.as_path()),
        &session,
        &cfg,
        home.as_deref(),
        seat_overrides.as_ref(),
        &mut seats,
        err
    ));

    // A fresh launch may have waited while another spelling took the name.
    // Keep the same guard through the working copy, stamp and publication.
    let lifecycle = if let Some(held) = lifecycle {
        held
    } else {
        let held = step!(lock_fresh(&sessions, &session, err));
        step!(preflight::check_spelling(&env.home, &session, request, err));
        held
    };
    if !resuming && copy.mode != Mode::Local {
        step!(preflight::create_working_copy(
            &env.cwd, &work_root, copy.mode, out, err
        ));
    }

    // Read only on resume, and only once the roster has been restored.
    let saved_layout = resuming.then(|| meta_value(&dir, "layout")).flatten();
    let layout = if plan.setup.is_some() && seats.len() == 1 {
        "lead-solo".to_owned()
    } else if seat_overrides
        .as_ref()
        .is_some_and(|snapshot| snapshot.colead_seated)
    {
        "lead-pair".to_owned()
    } else {
        session_layout(values.layout, saved_layout)
    };

    // ---- restored spawned seats, LEXED before anything is created ----
    if resuming {
        step!(lex_spawned_seats(
            &dir,
            &session,
            &cfg,
            &spawned_labels,
            home.as_deref(),
            err
        ));
    }

    let (chat, unusable) = chat_opens(values.meta_agent, orchestrator_seat, || {
        config::workspace_chat_window(env.global.as_deref(), env.local.as_deref())
    });
    if let Some(why) = unusable {
        writeln!(
            err,
            "Note: [workspace] chat: {why}; the chat window opens, as when it is unset."
        )?;
    }
    let mut shape = Session {
        name: session.clone(),
        mode: copy.mode,
        work_dir: copy.work_dir,
        origin: copy.origin,
        layout,
        look: values.look,
        chat,
        resuming,
        dir_created: false,
    };

    if plan.setup.is_some()
        && let Some(kick) = pending
    {
        kick(err);
    }
    build(
        &env,
        &mut shape,
        request,
        &seats,
        &cfg,
        (seat_overrides.as_ref(), &spawned_labels),
        WatchdogFacts {
            meta_agent: values.meta_agent,
            sweep_sec: values.sweep_sec.as_deref(),
            quota_every_secs: &cadences.quota_every_secs,
            idle_nudge_secs: &cadences.idle_nudge_secs,
            done_confirmations: &cadences.done_confirmations,
            quota: &cadences.quota,
        },
        parent.as_ref(),
        lifecycle,
        audit,
        (caller, restore),
        out,
        err,
    )
}

// ---------------------------------------------------------------------------
// the build: tmux, meta, assets, agents
// ---------------------------------------------------------------------------

/// Read the quota cadence through the existing strict workspace-key reader,
/// layering the project-local occurrence over the global one. That reader
/// preserves an explicit empty assignment as an error; here its logical value
/// is the empty string so the launch diagnostic can name it exactly.
fn configured_quota_every_secs(
    global: Option<&Path>,
    local: Option<&Path>,
) -> Result<Option<String>, String> {
    let read = |file: Option<&Path>| -> Result<Option<String>, String> {
        let Some(file) = file else {
            return Ok(None);
        };
        crate::config::read_global_workspace_key(file, "quota_every_secs").map_err(|why| {
            if why == "quota_every_secs has an invalid value" {
                String::new()
            } else {
                why
            }
        })
    };
    let global = read(global);
    match read(local) {
        Ok(Some(value)) => Ok(Some(value)),
        Ok(None) => global,
        Err(value) => Err(value),
    }
}

/// Read a strict unsigned-seconds knob while preserving malformed assignment
/// text for the launch diagnostic.
fn configured_unsigned_workspace_seconds(
    global: Option<&Path>,
    local: Option<&Path>,
    key: &str,
) -> Result<Option<String>, String> {
    let read = |file: Option<&Path>| -> Result<Option<String>, String> {
        let Some(file) = file else {
            return Ok(None);
        };
        crate::config::read_global_workspace_key(file, key).map_err(|why| {
            if why == format!("{key} has an invalid value") {
                String::new()
            } else {
                why
            }
        })
    };
    let global = read(global);
    match read(local) {
        Ok(Some(value)) => Ok(Some(value)),
        Ok(None) => global,
        Err(value) => Err(value),
    }
}

/// One seat, resolved to what the launch needs to start it.
struct Launching {
    slot: String,
    name: String,
    profile: String,
    /// The client override honored for this seat, if any: an explicit `@`
    /// selection this launch, else the recorded `client.<slot>` carried
    /// forward on a resume. `None` leaves the row absent.
    client: Option<String>,
    binary: String,
    tool: ToolKind,
    session_id: String,
    config_home: Option<String>,
    config_home_base: Option<String>,
    launch_id: String,
    pane: String,
    /// Authorized shell retained for relaunch because its recorded folder was unusable.
    folder_held: bool,
    /// Checked explicit worker folder to enter again if tmux fell back.
    resume_folder: Option<String>,
    command_snapshot: Option<config::ResolvedCommand>,
    /// The recorded profile this seat leaves for its `[profile_successors]`
    /// successor on this resume, `None` when its profile is kept or chosen.
    successor_of: Option<String>,
    /// The `[fast]` tier a fresh launch records for this seat; a resume carries
    /// the recorded row instead and ignores this.
    tier: Option<crate::meta::Tier>,
}

/// Watchdog launch facts published atomically with the rest of session meta.
#[derive(Clone, Copy)]
struct WatchdogFacts<'a> {
    meta_agent: bool,
    sweep_sec: Option<&'a str>,
    quota_every_secs: &'a str,
    idle_nudge_secs: &'a str,
    done_confirmations: &'a str,
    quota: &'a str,
}

/// The conversation id a launch carries for a seat: the stored one, or the
/// honest unknown.
///
/// A REBUILD never MINTS for a flag tool: a seat whose row is absent or
/// `pending` has no conversation to name, and a minted UUID would name one
/// that does not exist — the seat takes the fresh-start fallback instead, and
/// `_run` mints the new conversation's id at its own pre-exec. A
/// CREATE still mints: there the id IS the conversation about to open.
fn launch_session_id(stored: Option<String>, resuming: bool, tool: ToolKind) -> String {
    match stored {
        Some(id) => id,
        None if resuming => PENDING.to_owned(),
        None if launch::takes_launch_session_id(tool) => launch::generate_uuid(),
        None => PENDING.to_owned(),
    }
}

/// The stored conversation id a resume reuses for `slot`: an absent, empty
/// or `pending` row is no conversation at all, never a name.
fn stored_session_id(dir: &Path, slot: &str, resuming: bool) -> Option<String> {
    resuming
        .then(|| meta_value(dir, &format!("harness_session.{slot}")))
        .flatten()
        .filter(|id| !id.is_empty() && id != PENDING)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the frozen order, kept in one place — see the module docs"
)]
#[allow(
    clippy::too_many_lines,
    reason = "the frozen order, kept in one place: the autostart's startup status is one more step in it"
)]
fn build(
    env: &Env,
    shape: &mut Session,
    request: crate::lifecycle::aliases::Request,
    seats: &[Seat],
    cfg: &IdentityConfig,
    (seat_overrides, spawned_labels): (Option<&SeatOverrideSnapshot>, &[JudgedSpawned]),
    watchdog: WatchdogFacts<'_>,
    parent: Option<&FromProof>,
    lifecycle: std::fs::File,
    audit: Option<&mut dyn LaunchAudit>,
    (caller, restore): (Caller<'_>, Option<&crate::restore::Attempt>),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let server = env.server();
    let home = crate::doors::home();
    let sessions = env.sessions();
    let dir = sessions.join(&shape.name);
    let work_dir = shape.work_dir.display().to_string();

    let (lifecycle, core) = step!(claim_state(
        shape, request, &env.home, &sessions, &dir, lifecycle, err
    ));
    // Held until the watchdog pane is there and stamped: an `ae refresh` that
    // starts once the lifecycle lock is free again sees the pane, or waits its
    // turn. Taken before the first tmux write, so a launch that cannot have it
    // leaves no session that nobody watches.
    let starts = match crate::watchdog_lifecycle::hold_starts(
        &dir,
        crate::watchdog_lifecycle::START_LOCK_WAIT,
    ) {
        Ok(starts) => starts,
        Err(why) => {
            writeln!(
                err,
                "Error: an ae refresh or a watchdog start still works on '{}' ({why}); retry when it is done. Nothing was started.",
                shape.name
            )?;
            rollback_dir(shape, &dir, err)?;
            return Ok(EXIT_FAILED);
        }
    };
    // Before any tool writes its transcript again.
    if shape.resuming {
        if let Err(why) = crate::watchdog_glue::drop_beat(&dir) {
            writeln!(
                err,
                "Error: could not remove the watchdog beat of '{}' ({why}). Nothing was started.",
                shape.name
            )?;
            rollback_dir(shape, &dir, err)?;
            return Ok(EXIT_FAILED);
        }
        journal_restart_cuts((&dir, &shape.name), home.as_deref(), err);
    }
    let at = Building {
        server: &server,
        dir: &dir,
        work_dir: &work_dir,
        core: &core,
        startup: Startup::default(),
        restore,
    };

    // ---- the session and its first pane ----
    // The identity and the pane come out of the ONE command that created the
    // session; nothing is captured later through a reusable id.
    let Some((main_pane, live_session_id)) = new_session(&server, &shape.name, &work_dir) else {
        writeln!(err, "Error: could not create tmux session '{}'", shape.name)?;
        rollback_dir(shape, &dir, err)?;
        return Ok(EXIT_FAILED);
    };

    stamp_session(&server, env, shape, &main_pane, &core);
    if let Some(main) = seats.first() {
        name_agent_window(&server, &main_pane, &main.name);
    }

    // From here on every refusal rolls the whole launch back: the tmux
    // session is killed, and the state directory removed if this attempt
    // created it.
    let panes = match open_panes(at, shape, seats, &main_pane) {
        Ok(panes) => panes,
        Err(line) => return rollback_launch(shape, &dir, &server, &line, err),
    };
    let mut launching = match seat_roster(at, shape, seats, &panes, seat_overrides) {
        Ok(launching) => launching,
        Err(line) => return rollback_launch(shape, &dir, &server, &line, err),
    };
    // The automatic recovery proved it cannot keep the main conversation.
    // _run mints the id, exactly as on a resume without a recorded id.
    if matches!(caller.who, LaunchCaller::Automatic { fresh: true, .. })
        && let Some(main) = launching
            .iter_mut()
            .find(|row| row.slot == crate::watchdog::MAIN_SLOT)
    {
        PENDING.clone_into(&mut main.session_id);
    }
    let folder_alerts = if shape.resuming {
        match restore_spawned(
            at,
            shape,
            cfg,
            home.as_deref(),
            (seat_overrides, spawned_labels),
            &mut launching,
            err,
        ) {
            Ok(alerts) => alerts,
            Err(line) => return rollback_launch(shape, &dir, &server, &line, err),
        }
    } else {
        Vec::new()
    };
    let setup = seat_overrides.is_some_and(|s| !s.picks.is_empty());
    let uuid = match publish_meta(
        at,
        env,
        shape,
        &launching,
        watchdog,
        (parent, &live_session_id, setup),
        (caller, err),
    ) {
        Ok(uuid) => uuid,
        Err(line) => return rollback_launch(shape, &dir, &server, &line, err),
    };
    // The published meta now records each moved seat's successor: that is a
    // durable rewrite whatever the launch does next, so it is journaled here,
    // beside its publication, and a later rollback keeps both.
    journal_successors(&dir, &launching, caller, err);
    // Publish the shell in the roster, then exclude it for the whole startup,
    // even if its folder returns before the first command is sent.
    launching.retain(|seat| !seat.folder_held);
    if let Some(proof) = parent {
        let archives = env.home.join("archive");
        record::warn_missing_commit(&dir, shape, &archives, &proof.id, err);
        announce_inherited_goal(&dir, &archives, &proof.id, &shape.name, err);
    }
    if let Err(line) = write_assets(at, env, shape, &main_pane, &starts) {
        return rollback_launch(shape, &dir, &server, &line, err);
    }

    // Resume-only event retention, before the events pane starts tailing: the
    // log is append-only, so a long-lived session accumulates every resume.
    if shape.resuming {
        trim_events(&dir);
    }

    // Freshly created panes can still be inside shell init when tmux returns.
    std::thread::sleep(SHELL_SETTLE);

    let at = Building {
        startup: Startup::before_exec(&dir),
        ..at
    };
    let pending = match exec_seats(at, shape, &launching, setup, err)? {
        Ok(pending) => pending,
        Err(line) => return rollback_launch(shape, &dir, &server, &line, err),
    };

    // The start row, under the hold and before the session is handed over:
    // a session whose start cannot be journaled does not stay running. The
    // seat's audit then takes the published uuid before the hold ends.
    if let Err(why) = journal_launch_start(&dir, shape, &server, &uuid, audit.as_deref(), caller) {
        return rollback_unjournaled(shape, &dir, &server, &why, err);
    }
    if let Some(audit) = audit {
        audit.built(&uuid);
    }
    // The fleet feed's row, past the last rollback and still under the hold:
    // it names a launch that is handed over, never one that was undone.
    record_fleet_launch(&env.home, &dir, shape, &uuid, caller, err);
    if !folder_alerts.is_empty() && watchdog_enabled_for_session(&dir) {
        for alert in folder_alerts {
            crate::watchdog_daemon::record_startup_alert(
                &dir,
                &shape.name,
                (&alert.name, &alert.slot),
                crate::watchdog_daemon::StartupAlert::Ended(&alert.reason),
                err,
            );
        }
    }
    // The session is fully on disk; `ae end` may safely delete it, and the
    // capture children below are spawned detached past the hold.
    drop(lifecycle);

    // Rollback is unreachable past this point.
    let recover = matches!(caller.who, LaunchCaller::Automatic { .. });
    let chat = open_views(at, env, shape, (&main_pane, starts), recover, err)?;
    let mut tried = watch_trust(at, shape, &launching, &pending, err);
    let warnings = deliver_and_settle(at, shape, pending, &mut tried, err)?;
    starting_line(shape, None, true);

    // ---- post-launch capture ----
    // AFTER the deliveries, as before: the capture children poll the tools'
    // stores for a bounded 30 s, so the rollout the turn creates must already
    // be on disk when they start looking.
    capture::start(&dir, &launching_capture(&launching, shape.resuming));

    // ---- the Telegram bridge ----
    //
    // LAST, and after the session exists, deliberately: the bridge is
    // best-effort and strictly non-fatal. A session that is up is never failed
    // by a bridge that is not.
    if !env.no_autostart {
        autostart_telegram(env, shape, &dir, &server, err);
        // The Teams bridge only from its recorded source: never a first
        // activation, never a wait. A refusal is told to the launching human.
        let teams = crate::teams_lifecycle::autostart(&env.home, &server, env.no_autostart);
        if let Some(why) = teams.problem() {
            let _ = writeln!(err, "ae teams: skipped autostart — {why}");
        }
    }

    let _ = transport::run_tmux_op(&argv(&server, &Op::SelectPane { pane: &main_pane }));
    if let Some(chat) = &chat {
        let _ = transport::run_tmux_op(&argv(&server, &Op::SelectWindow { pane: chat }));
    }
    crate::autoupgrade::schedule();
    let mut reported = report_startup_dialogs(at, &shape.name, &launching, tried, out, err)?;
    let mut failures = Vec::new();
    let ended = report_ended_seats(at, &shape.name, &launching, &mut failures, err)?;
    let needs_prompt = !reported.prompts.is_empty();
    if let Some(attempt) = restore {
        // A consent hold already forwards the original dialogs on stderr.
        if reported.consent > 0 {
            reported.prompts.clear();
        }
        // A relaunch sends the start text again. A living seat needs both
        // the warning and any question that explains the delay.
        attempt.record_resumed(
            warnings
                .into_iter()
                .chain(reported.prompts)
                .filter(|(name, _)| !ended.contains(name))
                .map(|(_, line)| line)
                .chain(failures),
        );
    }
    if launching.iter().any(|agent| {
        agent.slot == crate::watchdog::MAIN_SLOT && ended.contains(&agent.name.as_str())
    }) {
        return Ok(EXIT_FAILED);
    }
    // The autostart's child carries the measured report as its status, so the
    // invocation that asked names it instead of reading the words back. A seat
    // held at the account-consent dialog is never reported as started.
    if reported.consent > 0 || (env.starter == Starter::Autostart && needs_prompt) {
        // The held seat is what the human sees on attach, not the chat.
        if let Some(pane) = reported.held.as_deref() {
            let _ = transport::run_tmux_op(&argv(&server, &Op::SelectWindow { pane }));
            let _ = transport::run_tmux_op(&argv(&server, &Op::SelectPane { pane }));
        }
        out.flush()?;
        return Ok(crate::orchestrator_autostart::NEEDS_HUMAN);
    }
    if shape.resuming {
        let lines = report_resumed_seats(at, &launching, &ended, restore.is_some());
        if let Some(attempt) = restore {
            attempt.record_resumed(lines);
        } else {
            for line in lines {
                writeln!(out, "{line}")?;
            }
        }
    }
    if let LaunchCaller::Login(started) = caller.who {
        started.set(true);
    }
    if !env.attach {
        writeln!(
            out,
            "Session '{}' started. Attach with: {}",
            shape.name,
            attach_hint(&server, &shape.name)
        )?;
        return Ok(0);
    }
    Ok(attach(&server, env, &shape.name, out)?)
}

// ---------------------------------------------------------------------------
// the pieces
// ---------------------------------------------------------------------------

/// The facts every step of one launch's build addresses: the server, the
/// session's state directory, its working directory and the resolved core.
#[derive(Clone, Copy)]
struct Building<'a> {
    server: &'a ServerId,
    dir: &'a Path,
    work_dir: &'a str,
    core: &'a Path,
    startup: Startup,
    restore: Option<&'a crate::restore::Attempt>,
}

/// A resume keeps the launch id. Only records appended after this point
/// can prove that this particular shell got as far as the tool.
#[derive(Clone, Copy, Default)]
pub(crate) struct Startup {
    offset: Option<u64>,
}

impl Startup {
    pub(crate) fn before_exec(dir: &Path) -> Self {
        let store = crate::store::open(dir);
        let offset = store.events_identity().map(|id| id.status().2).or_else(|| {
            matches!(
                crate::store::read_capped_in(dir, crate::store::EVENTS, 0),
                Ok(crate::store::SourceRead::Absent)
            )
            .then_some(0)
        });
        Self { offset }
    }

    fn entered(self, dir: &Path, slot: &str) -> Option<()> {
        let cursor = crate::events::Cursor {
            generation: 0,
            offset: self.offset?,
        };
        let launch = ready::recorded_launch(dir, slot)?;
        let prefix = format!("{slot}:{launch}:");
        let rows = crate::events::EventLog::discover(dir).drain(cursor).ok()?;
        rows.events.iter().any(|row| {
            row.target_slot.value() == Some(slot)
                && matches!(crate::conversation::decode(row), Some(Ok(record)) if record.start_key.starts_with(&prefix))
        }).then_some(())
    }

    /// The shell before exec and an interpreter still running a wrapper
    /// both look like a dead seat. Require the new record AND positive proof
    /// that the pane leader has its terminal back.
    pub(crate) fn ended(
        self,
        dir: &Path,
        server: &ServerId,
        pane: &str,
        slot: &str,
        tool: ToolKind,
    ) -> bool {
        if !tool.adapter().input.wait_for_process
            || pane.is_empty()
            || !matches!(
                deliver::observe_pane_liveness(server, dir, pane, slot),
                deliver::PaneLiveness::Dead
            )
            || self.entered(dir, slot).is_none()
        {
            return false;
        }
        let Some(pid) = transport::observe_pane_probe(server, pane).and_then(|probe| probe.pid)
        else {
            return false;
        };
        let argv = crate::procs::PsArgv::foreground_of(pid);
        matches!(transport::run_ps_observed(&argv), Some((true, line)) if crate::procs::foreground_tty(&line, pid).is_some())
    }

    /// An argv brief has no composer wait. Stop on the first sign that the
    /// tool has taken the terminal, or on a proven return to the shell.
    pub(crate) fn wait_for_input(
        self,
        dir: &Path,
        server: &ServerId,
        pane: &str,
        slot: &str,
        tool: ToolKind,
    ) {
        if !tool.adapter().input.wait_for_process {
            return;
        }
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            let (ok, flags) = transport::run_tmux_op(&argv(server, &Op::InputFlags { pane }));
            let mut fields = flags.trim_end_matches('\n').split(' ');
            let ready = ok
                && (fields.next() == Some("1")
                    || fields.next() == Some("1")
                    || fields.next() == Some("0"));
            if ready || self.ended(dir, server, pane, slot, tool) {
                return;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(START_POLL));
        }
    }
}

impl Building<'_> {
    fn ended(self, seat: &Launching) -> bool {
        self.startup
            .ended(self.dir, self.server, &seat.pane, &seat.slot, seat.tool)
    }
}

/// The shell can own the terminal before it has painted its prompt.
/// Recognize the line it used for input and strip any matching rows above
/// it too. A shell diagnostic such as "zsh: killed ..." can echo the command.
fn tool_output(frame: &str, timed_out: bool) -> Option<String> {
    let rows: Vec<_> = frame.trim_end().lines().collect();
    let (prompt, before) = rows.split_last()?;
    let Some(typed) = rows.iter().rposition(|row| {
        row.contains(" _run ")
            && !row
                .split_whitespace()
                .next()
                .is_some_and(|word| word.ends_with(':'))
    }) else {
        // A long help screen can scroll the command out of the capture.
        return Some(before.join("\n"));
    };
    // A prompt can change with the exit status. At the deadline keep the
    // output above that last line even if the prompt no longer matches.
    if typed >= before.len() || (!timed_out && !rows[typed].starts_with(prompt.trim_end())) {
        return None;
    }
    let output = &before[typed + 1..];
    let repeated = rows[..typed]
        .iter()
        .rev()
        .zip(output.iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    Some(output[..output.len() - repeated].join("\n"))
}

pub(crate) fn startup_reason(server: &ServerId, pane: &str) -> String {
    let until = Instant::now() + Duration::from_secs(1);
    let mut frame = String::new();
    let capture = loop {
        if let Some(current) = transport::capture_pane(server, pane) {
            frame = current;
        }
        let left = until.saturating_duration_since(Instant::now());
        if let Some(output) = tool_output(&frame, left.is_zero()) {
            break output;
        }
        if left.is_zero() {
            return "no output".to_owned();
        }
        std::thread::sleep(left.min(START_POLL));
    };
    let mut notice = None;
    let lines: Vec<_> = capture
        .lines()
        .map(|line| crate::board::terminal_text(&crate::goal::printable(line)))
        .map(|line| line.trim().to_owned())
        .filter(|line| {
            if line.starts_with("ae: could not start ") {
                notice = Some(line.clone());
            }
            !line.is_empty() && !line.starts_with("ae: ")
        })
        .collect();
    let mut best = notice.as_deref().unwrap_or("no output");
    let mut rank = 0;
    for (index, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("error") {
            best = if lower == "error" {
                lines.get(index + 1).unwrap_or(line)
            } else {
                line
            };
            break;
        }
        let score = if line.split_whitespace().nth(1).is_none() {
            1
        } else if lower.contains("error") {
            3
        } else {
            2
        };
        if score > rank {
            rank = score;
            best = line;
        }
    }
    crate::redact::redact_text(best)
        .0
        .chars()
        .take(200)
        .collect()
}

fn report_ended_seats<'a>(
    at: Building<'_>,
    session: &str,
    launching: &'a [Launching],
    failures: &mut Vec<String>,
    err: &mut impl Write,
) -> io::Result<Vec<&'a str>> {
    let mut ended = Vec::new();
    for seat in launching
        .iter()
        .filter(|seat| seat.slot == crate::watchdog::MAIN_SLOT)
        .chain(
            launching
                .iter()
                .filter(|seat| seat.slot != crate::watchdog::MAIN_SLOT),
        )
        .filter(|seat| at.ended(seat))
    {
        let reason = startup_reason(at.server, &seat.pane);
        let prefix = if seat.slot == crate::watchdog::MAIN_SLOT {
            "Error"
        } else {
            "ae"
        };
        let line = format!(
            "{prefix}: seat {} ({}) ended at its start: {reason} — fix it, then run: ae @{session} relaunch {}",
            seat.name, seat.slot, seat.name
        );
        writeln!(err, "{line}")?;
        if at.restore.is_some() {
            failures.push(line);
        }
        if watchdog_enabled_for_session(at.dir) {
            crate::watchdog_daemon::record_startup_alert(
                at.dir,
                session,
                (&seat.name, &seat.slot),
                crate::watchdog_daemon::StartupAlert::Ended(&reason),
                err,
            );
        }
        ended.push(seat.name.as_str());
    }
    Ok(ended)
}

/// Reclaim after the floor and under the name lock. Recheck at the final
/// directory claim too, so a fresh-name launch never writes through a link.
fn reclaim_launch_alias(dir: &Path, err: &mut impl Write) -> crate::error::Result<ControlFlow<u8>> {
    if let Err(why) = crate::lifecycle::aliases::reclaim(dir) {
        writeln!(
            err,
            "Error: could not reclaim the session alias '{}' ({why}).",
            dir.display()
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    if matches!(
        crate::teardown::classify_dir(dir),
        crate::teardown::DirKind::Symlink
    ) {
        writeln!(
            err,
            "Error: session path '{}' is a symlink; refusing to launch through it.",
            dir.display()
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    Ok(ControlFlow::Continue(()))
}

/// Lock a fresh name after the read-only checks and before its first claim.
fn lock_fresh(
    sessions: &Path,
    session: &str,
    err: &mut impl Write,
) -> crate::error::Result<ControlFlow<u8, std::fs::File>> {
    if let Err(why) = std::fs::create_dir_all(sessions) {
        writeln!(
            err,
            "Error: could not create {} ({why})",
            sessions.display()
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    let Ok(held) = crate::store::lock(
        &sessions.join(format!(".lifecycle.{session}.lock")),
        LIFECYCLE_WAIT,
    ) else {
        writeln!(
            err,
            "Error: another lifecycle operation (end) is in progress for '{session}' — retry shortly."
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    };
    Ok(ControlFlow::Continue(held))
}

/// Claim state under the guard carried from before working copy preparation.
fn claim_state(
    shape: &mut Session,
    request: crate::lifecycle::aliases::Request,
    root: &Path,
    sessions: &Path,
    dir: &Path,
    lifecycle: std::fs::File,
    err: &mut impl Write,
) -> crate::error::Result<ControlFlow<u8, (std::fs::File, PathBuf)>> {
    // Recheck before reclaim and publication under the same guard.
    if let ControlFlow::Break(code) = preflight::check_spelling(root, &shape.name, request, err)? {
        return Ok(ControlFlow::Break(code));
    }
    if let ControlFlow::Break(code) = reclaim_launch_alias(dir, err)? {
        return Ok(ControlFlow::Break(code));
    }

    let Some(core) = crate::shape::resolved_exe() else {
        writeln!(err, "Error: the core could not name its own binary.")?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    };

    // THE LAUNCH-ATTEMPT STAMP, and its position is the whole point: under the
    // lifecycle lock and BEFORE the first tmux create. A launch that then dies
    // between the create and the meta publication has still left the moment
    // behind, which is what lets a later reboot proof say "ae has not touched
    // this session since the host booted" without trusting facts the
    // publication may never have reached.
    //
    // CHECKED, never best-effort: a stamp that could not be written would make
    // the next reboot silently unprovable, so the launch is refused instead.
    //
    // Ownership as an explicit FACT: a state dir this attempt found is never a
    // state dir this attempt may remove.
    let found = node_exists(dir);
    let claimed = if found {
        restamp_found_dir(shape, dir, err)?
    } else {
        publish_stamped_dir(&shape.name, sessions, dir, err)?
    };
    if let ControlFlow::Break(code) = claimed {
        return Ok(ControlFlow::Break(code));
    }
    shape.dir_created = !found;
    Ok(ControlFlow::Continue((lifecycle, core)))
}

/// Stamp the state directory `dir` that this launch found.
fn restamp_found_dir(
    shape: &Session,
    dir: &Path,
    err: &mut impl Write,
) -> crate::error::Result<ControlFlow<u8>> {
    if let Err(why) = create_private_dir(dir) {
        writeln!(err, "Error: could not create {} ({why})", dir.display())?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    if let Err(why) =
        crate::store::open(dir).stamp_launch_attempt(crate::time::Timestamp::now().epoch())
    {
        unstamped(&shape.name, &why, err)?;
        rollback_dir(shape, dir, err)?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    Ok(ControlFlow::Continue(()))
}

/// A crash writes no cut row. Before a resume starts a tool again, name each seat whose
/// conversation ends inside a turn of its last run, unless `ae stop` ended that run: a stop
/// names its own cuts. Without proof no word.
fn journal_restart_cuts((dir, name): (&Path, &str), home: Option<&Path>, err: &mut impl Write) {
    let bytes = meta::read_bytes(dir).unwrap_or_default();
    let meta = Meta::parse(&String::from_utf8_lossy(&bytes));
    let read = crate::session::SessionRead::open(dir).ok();
    let (Some(started), Some(read)) = (meta.started_epoch(), read) else {
        return;
    };
    if crate::restore::ledger(Some(&read), started) != crate::restore::Ledger::Clear {
        return;
    }
    let id = meta::session_id_in(dir);
    let key = crate::events::SessionKey::new(name, &id);
    let now = crate::time::Timestamp::now();
    let mut rows = String::new();
    for seat in meta.roster() {
        let (slot, agent) = (seat.slot.as_str(), seat.name.as_str());
        // What came before the seat's newest start was judged at that start.
        let newest = (read.events.iter())
            .rposition(|event| crate::conversation::start_row(event, key, slot, agent));
        let mut after = read.events.iter().skip(newest.unwrap_or(0));
        if after.any(|event| crate::conversation::cut_row(event, key, slot, agent)) {
            continue;
        }
        let since = newest
            .and_then(|at| read.events.get(at))
            .map_or(started, |event| event.ts.epoch());
        let tool = ToolKind::from_binary_name(seat.binary.as_deref().unwrap_or_default());
        if crate::board::filestate::ends_mid_turn((dir, &meta, home), seat, tool, since) {
            let about = crate::effort_journal::DiscardSeat {
                session: name,
                session_id: &id,
                slot,
                agent,
            };
            let action = crate::conversation::TURN_CUT;
            let words = crate::conversation::RESTART_CUT_WORDS;
            rows += &crate::effort_journal::line(now, &about, action, "", words);
            rows.push('\n');
        }
    }
    if !rows.is_empty()
        && let Err(why) = crate::store::open(dir).append_event(&rows)
    {
        let _ = writeln!(
            err,
            "Warning: {name}: the cut turns were not recorded ({why})"
        );
    }
}

/// Make the state directory `dir`, which does not exist, so that it never
/// shows without its launch-attempt stamp: a role census reads a directory
/// with neither meta nor stamp as damage. It is made and stamped under a
/// private sibling name that no session listing reads, then renamed to `dir`.
/// A claim that stops short of that name gets its cleanup attempt before
/// anything is said; one that holds more than this attempt wrote stays, and
/// the line says so.
fn publish_stamped_dir(
    name: &str,
    sessions: &Path,
    dir: &Path,
    err: &mut impl Write,
) -> crate::error::Result<ControlFlow<u8>> {
    let claim = sessions.join(format!(".claim.{name}.{}", launch::generate_uuid()));
    if let Err(why) = create_claim_dir(&claim) {
        writeln!(err, "Error: could not create {} ({why})", dir.display())?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    // From here the claim is this attempt's own.
    let mut warnings = Vec::new();
    let Err(stopped) = place_claim(&claim, dir, &mut warnings) else {
        let _ = err.write_all(&warnings);
        return Ok(ControlFlow::Continue(()));
    };
    let removed = discard_claim(&claim, matches!(stopped, Stopped::Unplaced(_)));
    let _ = err.write_all(&warnings);
    match &stopped {
        Stopped::Unstamped(why) => unstamped(name, why, err)?,
        Stopped::Unprivate(why) | Stopped::Unplaced(why) => {
            writeln!(err, "Error: could not create {} ({why})", dir.display())?;
        }
    }
    match removed {
        Ok(()) => writeln!(
            err,
            "ae: session state removed — this launch created it; nothing left to reattach to."
        )?,
        Err(why) => writeln!(
            err,
            "ae: session state KEPT — could not remove '{}' ({why}).",
            claim.display()
        )?,
    }
    Ok(ControlFlow::Break(EXIT_FAILED))
}

/// A new directory, never one that is already there.
fn create_claim_dir(claim: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new().mode(0o700).create(claim)
}

/// Where a claim stopped short of its session name.
enum Stopped {
    /// It could not be set to 0700, so nothing is in it.
    Unprivate(io::Error),
    /// Its launch-attempt stamp could not be written.
    Unstamped(io::Error),
    /// It is stamped, and could not be put at its session name.
    Unplaced(io::Error),
}

/// Set `claim` to 0700, stamp it and rename it to `dir`, which must still be
/// free: the stamp's `fsync` can take long, and a node that appeared there
/// meanwhile is never replaced. One that a writer outside the name's
/// lifecycle lock puts there between that check and the rename refuses the
/// rename, except an empty directory, which the rename replaces.
fn place_claim(claim: &Path, dir: &Path, warnings: &mut impl Write) -> Result<(), Stopped> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(claim, std::fs::Permissions::from_mode(0o700))
        .map_err(Stopped::Unprivate)?;
    crate::store::open(claim)
        .stamp_launch_attempt(crate::time::Timestamp::now().epoch())
        .map_err(Stopped::Unstamped)?;
    let _publication = crate::store::binding::exclude(dir).map_err(Stopped::Unplaced)?;
    if node_exists(dir) {
        return Err(Stopped::Unplaced(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "something else appeared there while the launch claimed it",
        )));
    }
    crate::lifecycle::aliases::expire(dir, warnings).map_err(Stopped::Unplaced)?;
    std::fs::rename(claim, dir).map_err(Stopped::Unplaced)
}

/// Remove a claim directory that never became a session directory: the stamp
/// this attempt wrote, when `stamped`, then the directory only while empty.
///
/// # Errors
///
/// Why the directory stays.
fn discard_claim(claim: &Path, stamped: bool) -> io::Result<()> {
    if stamped {
        let _ = std::fs::remove_file(crate::store::open(claim).launch_attempt_path());
    }
    std::fs::remove_dir(claim)
}

/// The refusal line of a launch whose attempt could not be stamped.
fn unstamped(name: &str, why: &io::Error, err: &mut impl Write) -> io::Result<()> {
    writeln!(
        err,
        "Error: could not record the launch attempt for '{name}' ({why}). No tmux session was created."
    )
}

/// Every seat's pane: the main pane, then one per worker by layout, the
/// layout applied, and each pane stamped with its seat. Answers the panes in
/// seat order, or the line a failed worker pane refuses with.
fn open_panes(
    at: Building<'_>,
    shape: &Session,
    seats: &[Seat],
    main_pane: &str,
) -> Result<Vec<String>, String> {
    let mut panes = vec![main_pane.to_owned()];
    let workers = seats.len().saturating_sub(1);
    let window = format!("{}:", tmux::session_target(&shape.name));
    for (index, seat) in seats.iter().skip(1).enumerate() {
        let created = match worker_placement(&shape.layout, index) {
            WorkerPane::NewWindow => new_window(at.server, &window, &seat.name, at.work_dir),
            WorkerPane::Split { of, dir } => {
                let target = match of {
                    PaneRef::First => &panes[0],
                    PaneRef::Last => &panes[panes.len() - 1],
                    PaneRef::Window => &window,
                };
                split(at.server, target, at.work_dir, dir)
            }
        };
        let Some(pane) = created else {
            return Err(format!("Error: could not create a pane for worker {index}"));
        };
        panes.push(pane);
    }
    apply_layout(at.server, shape, &panes, workers);

    // Pane stamps.
    for (index, seat) in seats.iter().enumerate() {
        stamp_pane(
            at.server,
            &panes[index],
            &seat.name,
            &seat.slot,
            &seat.profile,
        );
    }
    Ok(panes)
}

/// The roster, and the ids each seat launches with: the recorded client rows,
/// re-read under the lifecycle lock on a resume, decide each seat's client;
/// a resume reuses each seat's recorded ids and homes. Answers one
/// [`Launching`] per seat, or the line the first refusal prints.
fn seat_roster(
    at: Building<'_>,
    shape: &Session,
    seats: &[Seat],
    panes: &[String],
    seat_overrides: Option<&SeatOverrideSnapshot>,
) -> Result<Vec<Launching>, String> {
    let recorded_meta: Option<Meta> = if shape.resuming {
        // A read failure refuses, never launders toward None: a later
        // successful raw rebuild would drop the client rows and switch the
        // seats' accounts.
        let bytes = meta::read_bytes(at.dir)
            .map_err(|why| format!("cannot read the meta to carry recorded clients: {why}"))?;
        Some(Meta::parse(&String::from_utf8_lossy(&bytes)))
    } else {
        None
    };
    let mut launching: Vec<Launching> = Vec::new();
    for (index, seat) in seats.iter().enumerate() {
        let client = seat_client(&shape.name, seat, recorded_meta.as_ref())?;
        let stored = stored_session_id(at.dir, &seat.slot, shape.resuming);
        let session_id = launch_session_id(stored, shape.resuming, seat.tool);
        let launch_id = launch_token(
            seat.tool,
            shape
                .resuming
                .then(|| meta_value(at.dir, &format!("launch_id.{}", seat.slot)))
                .flatten(),
        );
        let proof = seat_overrides
            .and_then(|snapshot| snapshot.picks.get(index))
            .and_then(|pick| pick.store.as_ref());
        launching.push(Launching {
            slot: seat.slot.clone(),
            name: seat.name.clone(),
            profile: seat.profile.clone(),
            client,
            binary: seat.binary.clone(),
            tool: seat.tool,
            session_id,
            config_home: proof.map(|row| row.row.clone()).or_else(|| {
                shape
                    .resuming
                    .then(|| meta_value(at.dir, &format!("config_home.{}", seat.slot)))
                    .flatten()
                    .filter(|value| !value.is_empty())
            }),
            config_home_base: proof.and_then(|row| row.base.clone()).or_else(|| {
                shape
                    .resuming
                    .then(|| meta_value(at.dir, &format!("config_home_base.{}", seat.slot)))
                    .flatten()
                    .filter(|value| !value.is_empty())
            }),
            launch_id,
            pane: panes[index].clone(),
            folder_held: false,
            resume_folder: None,
            command_snapshot: seat_overrides.map(|_| seat.command.clone()),
            successor_of: seat_overrides.and_then(|snapshot| {
                snapshot
                    .overrides
                    .iter()
                    .find(|replacement| replacement.agent == seat.name)
                    .and_then(|replacement| replacement.successor_of.clone())
            }),
            tier: seat.tier,
        });
    }
    Ok(launching)
}

/// Keep the reason until the launch has a start row and can no longer roll back.
struct FolderAlert {
    name: String,
    slot: String,
    reason: String,
}

/// An unusable worker folder leaves a stamped shell for relaunch. Only an
/// authorized seat gets here. A composed authority hold has no pane.
fn restored_window(
    at: Building<'_>,
    session: &str,
    entry: &mut Spawned,
    bytes: &[u8],
    parsed: &Meta,
    alerts: &mut Vec<FolderAlert>,
    err: &mut impl Write,
) -> Result<(String, bool, Option<String>), String> {
    // A broken row refuses the rebuild. Only a valid row can hold one seat.
    let recorded = meta::raw_seat_work_dir(bytes, &entry.slot)?;
    let required = recorded.is_some() || entry.profile.contains(':');
    let mut held = None;
    let mut resume_folder = None;
    if let Some(path) = recorded {
        match meta::checked_explicit_pane_start_dir(parsed, &entry.slot) {
            Ok(folder) => resume_folder = Some(folder),
            Err(why) => {
                held = Some((path, why));
                if let Some(original) = entry.successor_of.take() {
                    entry.profile = original;
                }
            }
        }
    }
    let target = format!("{}:", tmux::session_target(session));
    let start = resume_folder.as_deref().unwrap_or(at.work_dir);
    let Some(pane) = new_window(at.server, &target, &entry.name, start) else {
        if required {
            return Err(format!(
                "Error: could not create the window for {} ({}). Retry resume.",
                entry.name, entry.profile
            ));
        }
        return Ok((String::new(), false, None));
    };
    stamp_pane(at.server, &pane, &entry.name, &entry.slot, &entry.profile);
    if required {
        let fact = |key| transport::observe_pane_option(at.server, &pane, key);
        if fact("@ae_agent").as_deref() != Some(entry.name.as_str())
            || fact("@ae_slot").as_deref() != Some(entry.slot.as_str())
        {
            return Err(format!(
                "Error: could not identify the pane for {}.",
                entry.name
            ));
        }
    }
    if let Some((path, why)) = &held {
        let reason = format!(
            "{why} After you restore {path}, run ae @{session} relaunch {}.",
            entry.name
        );
        let line = format!("ae: {} is down. {reason}", entry.name);
        let _ = writeln!(err, "{line}");
        if let Some(attempt) = at.restore {
            attempt.record_resumed([line]);
        }
        alerts.push(FolderAlert {
            name: entry.name.clone(),
            slot: entry.slot.clone(),
            reason,
        });
    }
    Ok((pane, held.is_some(), resume_folder))
}

/// A resume's spawned agents, restored in slot order after the seats, each in
/// a window of its own; the split layouts are then rebalanced. Return the
/// folder alerts for publication after the start row or the first refusal.
fn restore_spawned(
    at: Building<'_>,
    shape: &Session,
    cfg: &IdentityConfig,
    home: Option<&Path>,
    (seat_overrides, judged): (Option<&SeatOverrideSnapshot>, &[JudgedSpawned]),
    launching: &mut Vec<Launching>,
    err: &mut impl Write,
) -> Result<Vec<FolderAlert>, String> {
    let mut alerts = Vec::new();
    let SpawnedSnapshot {
        entries,
        bytes,
        parsed,
    } = spawned_snapshot(at.dir, &shape.name, Some(cfg), judged)?;
    for mut entry in entries {
        // A profile that is not configured on THIS machine keeps its seat
        // VERBATIM at its original index — a later resume with the profile
        // configured restores the worker, and preserving the index keeps
        // the slot key stable for any in-flight request addressed to it.
        let command = match restored_command(at.dir, cfg, &entry, judged, &shape.name, home) {
            Err(why) if entry.profile.contains(':') => {
                let _ = writeln!(err, "{why}");
                if let Some(attempt) = at.restore {
                    attempt.record_resumed([why]);
                }
                None
            }
            result => result?,
        }
        .unwrap_or_else(|| IdentityConfig::resolved_snapshot(""));
        let (pane, folder_held, resume_folder) = if command.as_str().is_empty() {
            (String::new(), false, None)
        } else {
            restored_window(
                at,
                &shape.name,
                &mut entry,
                &bytes,
                &parsed,
                &mut alerts,
                err,
            )?
        };
        let tool = if entry.profile.contains(':') {
            ToolKind::from_binary_name(entry.binary.rsplit('/').next().unwrap_or_default())
        } else {
            ToolKind::from_cmd(command.as_str())
        };
        let prior = meta::first_value(&bytes, &format!("launch_id.{}", entry.slot))
            .map(|value| String::from_utf8_lossy(value).into_owned());
        let launch_id = if folder_held || entry.profile.contains(':') {
            prior.unwrap_or_default()
        } else {
            launch_token(tool, prior)
        };

        // A composed snapshot is only a comparison for a new resolution.
        // Ordinary labeled seats run the preflight command unchanged.

        let command_snapshot =
            (seat_overrides.is_some() || entry.client.is_some() || entry.successor_of.is_some())
                && !command.as_str().is_empty();
        launching.push(Launching {
            slot: entry.slot,
            name: entry.name,
            profile: entry.profile,
            client: entry.client,
            binary: entry.binary,
            tool,
            session_id: entry.harness_session,
            config_home: entry.config_home,
            config_home_base: entry.config_home_base,
            launch_id,
            pane,
            folder_held,
            resume_folder,
            command_snapshot: command_snapshot.then_some(command),
            successor_of: entry.successor_of,
            tier: None,
        });
    }
    if let Some(layout) = respawn_layout(&shape.layout) {
        let target = format!("{}:", tmux::session_target(&shape.name));
        let _ = transport::run_tmux_op(&argv(
            at.server,
            &Op::SelectLayout {
                target: &target,
                layout,
            },
        ));
    }
    Ok(alerts)
}

/// The meta, published as ONE document, and the canonical session uuid that
/// document records (empty when it records none valid). Answers the line a
/// refusal prints.
fn publish_meta(
    at: Building<'_>,
    env: &Env,
    shape: &Session,
    launching: &[Launching],
    watchdog: WatchdogFacts<'_>,
    (parent, live_session_id, setup): (Option<&FromProof>, &ProvenIdentity, bool),
    (caller, err): (Caller<'_>, &mut impl Write),
) -> Result<String, String> {
    let mut document = meta_document(env, shape, launching, watchdog, parent)
        .map_err(|why| format!("Error: {why}"))?;
    if setup {
        document.push_str("setup=1\n");
    }
    record::journal_pending(at.dir, shape, launching, &document, caller, err)?;
    let published = publish_meta_and_seed_uuid(
        at.server,
        Some(live_session_id),
        at.dir,
        shape.resuming,
        &document,
    );
    if published.is_err() {
        return Err("Error: the session meta could not be published.".to_owned());
    }
    Ok(document_uuid(&document))
}

/// The session's assets: the helper links and the workspace manifest.
/// Answers the line a refusal prints.
fn write_assets(
    at: Building<'_>,
    env: &Env,
    shape: &Session,
    main_pane: &str,
    starts: &crate::watchdog_lifecycle::Starts,
) -> Result<(), String> {
    // RESOLVED, not as invoked: the helper links published below must name the
    // immutable core, not `~/.local/bin/ae`. macOS answers `current_exe()` with
    // the path this process was exec'd BY, so on an installed machine the raw
    // answer is the command symlink — and a session whose helpers pointed at it
    // would follow the next `ae upgrade` to a core it was never built against.
    assets::write_helpers(at.dir, at.core, starts).map_err(|why| format!("Error: {why}"))?;
    let manifest = crate::render::manifest_document(
        at.dir,
        &shape.name,
        at.work_dir,
        &shape.origin.display().to_string(),
        shape.mode.as_str(),
        main_pane,
        &env.config_files(),
    );
    assets::publish_document(&at.dir.join("workspace.md"), &manifest)
        .map_err(|why| format!("Error: could not write the workspace manifest ({why})."))
}

/// Launch scripts, and the paste into each pane's shell: phase 1 of the start,
/// the EXEC half only. Answers each seat's carried launch turn, in roster
/// order, or the line a refusal prints.
///
/// Each seat's tool is started and its launch turn, if any, is CARRIED, never
/// delivered. The deliveries wait below the monitors, because a gated prompt
/// delivery blocks up to 45 s per seat on the tool's input readiness and the
/// monitor panes must not wait on any seat. The gate is evaluated here, at
/// exec time: `_run` publishes the start marker pre-exec on Create, so a
/// later re-read of `resuming_seat` would wrongly paste a fresh seat.
fn exec_seats<'l>(
    at: Building<'_>,
    shape: &Session,
    launching: &'l [Launching],
    setup: bool,
    err: &mut impl Write,
) -> io::Result<Result<Vec<(&'l Launching, LaunchTurn)>, String>> {
    let mut pending: Vec<(&Launching, LaunchTurn)> = Vec::with_capacity(launching.len());
    for agent in launching {
        // A seat with no pane is a preserved roster row, not an agent to start.
        if agent.pane.is_empty() {
            continue;
        }
        starting_line(shape, Some(&agent.name), false);
        match start_agent(shape, at.dir, at.core, agent, at.server, setup, err)? {
            Err(why) => return Ok(Err(format!("Error: {why}"))),
            Ok(Some(turn)) => pending.push((agent, turn)),
            Ok(None) => {}
        }
    }
    Ok(Ok(pending))
}

/// The session's views, opened past the lock and before the phase-2
/// deliveries: the monitor panes, the chat as the first window, and the
/// per-window half of the look. Answers the chat's pane, if one opened.
fn open_views(
    at: Building<'_>,
    env: &Env,
    shape: &Session,
    (main_pane, starts): (&str, crate::watchdog_lifecycle::Starts),
    recover: bool,
    err: &mut impl Write,
) -> io::Result<Option<String>> {
    // ---- the monitor panes ----
    // BEFORE the phase-2 deliveries: every fleet-line value is
    // watchdog-published, so a launch blocked in a readiness wait must still
    // show a live status line. Rollback is unreachable past phase 1, so these
    // panes cannot orphan.
    let events_pane = ensure_events_pane(at.server, &shape.name, at.dir);
    if let Some(anchor) = &events_pane {
        start_watchdog_pane(
            shape,
            at.dir,
            at.server,
            anchor,
            env.no_autostart,
            recover,
            err,
        )?;
    } else if !env.no_autostart && (recover || watchdog_enabled_for_session(at.dir)) {
        writeln!(
            err,
            "ae: the monitor window of '{}' could not be opened, so it has no watchdog; run ae watchdog start {}.",
            shape.name, shape.name
        )?;
    }
    drop(starts);

    // ---- the chat, as the session's first window ----
    // A VIEW, not a seat: opened once every seat and monitor window exists,
    // ahead of the look sweep and the phase-2 waits. One that cannot be
    // opened leaves the launch standing, named on stderr and in the journal.
    let chat = if shape.chat {
        let config = env
            .global
            .clone()
            .unwrap_or_else(|| env.home.join("config"));
        let home = crate::console::toggle::Home::of(&env.home, &config, Some(at.dir));
        open_first_chat(at.server, &shape.name, at.dir, home, err)?
    } else {
        None
    };
    if chat.is_some() {
        stamp_client_session_hook(at.server, &shape.name, main_pane, true);
    }

    // ---- the per-window half of the look ----
    // Every window a layout, a seat or a monitor created is stamped; the
    // phase-2 deliveries create no window, so stamping ahead of them keeps
    // the contract and the look off the readiness wait. The watchdog
    // restamps whatever appears after this.
    stamp_windows(at.server, &shape.name, &shape.look);
    Ok(chat)
}

/// Name the seat a restore or resume starts or waits on, on the real stderr (a
/// restore collects the rest): a terminal rewrites one line, a pipe adds one.
/// No `seat` clears a terminal's line.
fn starting_line(shape: &Session, seat: Option<&str>, waiting: bool) {
    let (terminal, session) = (io::stderr().is_terminal(), &shape.name);
    if shape.resuming && terminal {
        let line = seat.map(|name| format!("ae: starting {name} ({session})\r"));
        let _ = write!(io::stderr(), "\r\x1b[K{}", line.unwrap_or_default());
    } else if let Some(name) = seat.filter(|_| shape.resuming && !waiting) {
        let _ = writeln!(io::stderr(), "ae: starting {name} ({session})");
    }
}

/// A command can wait for the same seat more than once.
/// Only the first wait to reach three seconds names the seat.
pub(crate) struct SeatWait<'a> {
    name: &'a str,
    slot: &'a str,
    reported: bool,
}

impl<'a> SeatWait<'a> {
    pub(crate) fn new(name: &'a str, slot: &'a str) -> Self {
        Self {
            name,
            slot,
            reported: false,
        }
    }

    /// A Codex gets 30 seconds for each text. They include the send lock
    /// and the proof that the text went in.
    pub(crate) fn turn<T>(&mut self, wait: impl FnOnce() -> T) -> T {
        self.during(", up to 30s: it has not accepted the start text yet", wait)
    }

    /// Restore collects diagnostics for a later report. Progress belongs
    /// directly on the terminal while the caller still owns this wait.
    pub(crate) fn during<T>(&mut self, reason: &str, wait: impl FnOnce() -> T) -> T {
        use std::sync::mpsc::{self, RecvTimeoutError};

        if self.reported || !io::stderr().is_terminal() {
            return wait();
        }
        let (stop, timer) = mpsc::channel::<()>();
        let Self { name, slot, .. } = *self;
        std::thread::scope(|scope| {
            let notice = std::thread::Builder::new().spawn_scoped(scope, move || {
                if timer.recv_timeout(Duration::from_secs(3)) != Err(RecvTimeoutError::Timeout) {
                    return false;
                }
                let _ = writeln!(io::stderr(), "ae: waiting for {name} ({slot}){reason}");
                true
            });
            let result = wait();
            // Disconnect even on an early return. The join keeps a notice
            // from following the command's final verdict.
            drop(stop);
            self.reported = notice.is_ok_and(|handle| handle.join().unwrap_or(false));
            result
        })
    }
}

/// One fresh launch shares 15 failed readiness waits across its turnless
/// seats. Each wait takes a second of polls plus the pane reads. A ready
/// seat costs no wait.
const TRUST_WAITS: u8 = 15;
const TRUST_GUARD: Duration = Duration::from_mins(2);

/// Startup reporting samples the whole roster in these rounds. A seat that
/// has drawn either a known dialog or a settled composer uses no more samples.
/// Claude 2.1.330 drew the settings dialog footer after 0.41–0.45 s in three
/// private tmux runs. Eight reads leave time for that draw before attach.
const STARTUP_READS: u32 = 8;
const STARTUP_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// A reused launch id alone cannot distinguish this start from the last.
/// Ask the same live-start reader as the chat, sharing one process table.
fn report_resumed_seats(
    at: Building<'_>,
    launching: &[Launching],
    ended: &[&str],
    restoring: bool,
) -> Vec<String> {
    let name = at
        .dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let read = crate::session::SessionRead::open(at.dir).ok();
    let bytes = meta::read_bytes(at.dir).unwrap_or_default();
    let meta = Meta::parse(&String::from_utf8_lossy(&bytes));
    let panes = transport::observe_watch_panes(at.server, name).unwrap_or_default();
    let table = std::cell::OnceCell::new();
    let table = || table.get_or_init(crate::procs::snapshot).as_deref();
    // A cut is named at each start: turns after this one answer ae's launch text.
    let home = crate::doors::home();
    let started = meta.started_epoch().unwrap_or(i64::MAX);
    let reach = (home.as_deref(), started.saturating_mul(1_000_000));
    let mut lines = Vec::new();
    for agent in launching {
        if ended.contains(&agent.name.as_str()) {
            continue;
        }
        let row = meta.roster().iter().find(|row| row.slot == agent.slot);
        if let (Some(row), Some(read)) = (row, read.as_ref())
            && let Some((_, words)) =
                crate::board::open_cut(&read.events, (name, at.dir), row, reach)
        {
            lines.push(format!("Session '{name}': {} {words}", agent.name));
        }
        let pid = panes
            .iter()
            .find(|pane| pane.pane_id == agent.pane)
            .and_then(|pane| pane.pane_pid);
        if let Some(crate::conversation::Verdict::Current(record)) = crate::session::conversation_of(
            &meta,
            read.as_ref(),
            &agent.slot,
            crate::digest::Status::Running,
            Some(true),
            pid,
            &table,
        ) && let Some(message) = crate::conversation::never_used(
            at.dir,
            (name, agent.slot.as_str(), agent.name.as_str()),
            &record,
        )
        .then(|| {
            format!(
                "{}: no earlier use on record; it starts a new conversation (a turn typed only in its pane is not recorded)",
                agent.name
            )
        })
        .or_else(|| crate::conversation::said(&record, &agent.name))
        {
            lines.push(format!("Session '{name}': {message}"));
        }
    }
    // A seat held at a shell for a missing folder still owes its replies.
    // Count the published roster, including seats omitted from the live start.
    if restoring && let Some(inbox) = launch::OpenRequests::read(at.dir) {
        let mut counts = Vec::new();
        for seat in meta.roster() {
            let count = inbox.for_seat(&seat.slot).count();
            if count > 0 {
                counts.push(format!("{} {count}", seat.name));
            }
        }
        if !counts.is_empty() {
            lines.push(format!(
                "ae: {name} has open requests: {}",
                counts.join(", ")
            ));
        }
    }
    lines
}

/// What the startup read reported: the human prompts it named, and apart from
/// them the account-consent holds, after which the launch is not "started".
#[derive(Debug, Default, Clone)]
struct Reported<'a> {
    prompts: Vec<(&'a str, String)>,
    consent: usize,
    /// The pane of the first seat held at the account-consent dialog: the
    /// one the human must see on attach, so the launch selects it last.
    held: Option<String>,
}

fn report_startup_dialogs<'a>(
    at: Building<'_>,
    session: &str,
    launching: &'a [Launching],
    mut tried: Vec<String>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Reported<'a>> {
    let server = at.server;
    let watched = watchdog_enabled_for_session(at.dir);
    let mut reported = Reported::default();
    let mut waiting: Vec<_> = launching
        .iter()
        .filter(|agent| !agent.pane.is_empty() && deliver::prompt_row(Some(agent.tool)))
        .collect();
    for round in 0..STARTUP_READS {
        if waiting.is_empty() {
            break;
        }
        let mut drawing = Vec::new();
        for agent in waiting {
            let input = agent.tool.adapter().input;
            let read_screen =
                || deliver::prompt_hold(server, &agent.pane, input.model, Some(agent.tool));
            let (mut capture, mut read) = read_screen();
            // The tool can replace a ready composer with a trust block. Use
            // the same proof and send lock as the wait, at most once per seat.
            if matches!(&read, deliver::PromptRead::Drawn(prompt) if prompt.trust.is_some())
                && !tried.contains(&agent.slot)
            {
                let answer =
                    crate::autotrust::in_wait(at.dir, server, &agent.slot, &agent.pane, err);
                tried.push(agent.slot.clone());
                if answer != crate::autotrust::InWait::Stop {
                    (capture, read) = read_screen();
                }
            }
            if let deliver::PromptRead::Drawn(prompt) = read {
                if prompt.kind == crate::watchdog::DialogKind::AccountSession {
                    // A resume ae made onto another login holds: named by the
                    // store the seat recorded, never by the dialog's text.
                    let target = crate::seat_relaunch::Target {
                        agent: agent.name.clone(),
                        slot: agent.slot.clone(),
                        pane: agent.pane.clone(),
                        server: server.clone(),
                    };
                    let store = agent.config_home.as_deref().unwrap_or_default();
                    let hold = crate::seat_relaunch::consent_hold(
                        &target,
                        crate::seat_relaunch::recorded_store(store),
                        &agent.profile,
                    );
                    writeln!(out, "Session '{session}' seat {hold}")?;
                    reported.consent += 1;
                    reported.held.get_or_insert_with(|| agent.pane.clone());
                } else if let Some(notice) = prompt.startup_notice() {
                    let notice = crate::board::terminal_text(&notice);
                    let line = format!(
                        "Session '{session}' seat {} ({}) needs a human — {notice}",
                        agent.name, agent.slot
                    );
                    writeln!(out, "{line}")?;
                    reported.prompts.push((agent.name.as_str(), line));
                } else {
                    continue;
                }
                if watched {
                    crate::watchdog_daemon::record_startup_alert(
                        at.dir,
                        session,
                        (&agent.name, &agent.slot),
                        crate::watchdog_daemon::StartupAlert::Prompt(&prompt),
                        err,
                    );
                }
            } else if !capture
                .as_deref()
                .is_some_and(|frame| startup_composer(frame, agent.tool))
                && !at.ended(agent)
            {
                drawing.push(agent);
            }
        }
        waiting = drawing;
        if !waiting.is_empty() && round + 1 < STARTUP_READS {
            std::thread::sleep(STARTUP_POLL);
        }
    }
    out.flush()?;
    Ok(reported)
}

/// Codex draws its input box before it decides whether to ask for folder trust.
fn startup_composer(frame: &str, tool: ToolKind) -> bool {
    let input = tool.adapter().input;
    if input.model == crate::tool::InputModel::StyleDelimited
        && crate::harness_state::codex_starting(&deliver::printed_rows(frame))
    {
        return false;
    }
    deliver::region::composer_drawn(frame, input.model, input.composed)
}

/// The folder choice also draws a `›` row. Check that the input on this
/// same screen is empty before ending the watch.
fn trust_composer(frame: &str, tool: ToolKind) -> bool {
    deliver::region::occupancy(frame, tool.input_model()) == deliver::region::Occupancy::Idle
        && !crate::harness_state::codex_starting(&deliver::printed_rows(frame))
}

/// The first Codex box passes the input gate without sleeping. Give it
/// the same two half-second polls as any other unsettled pane.
fn trust_ready(server: &ServerId, agent: &Launching) -> bool {
    if agent.tool.input_model() != crate::tool::InputModel::StyleDelimited {
        return true;
    }
    for _ in 0..chunk_polls(agent.tool.input_model()) {
        let screen = transport::capture_screen(server, &agent.pane, crate::tmux::Styling::Escapes);
        if screen
            .as_deref()
            .is_some_and(|frame| trust_composer(frame, agent.tool))
        {
            return true;
        }
        std::thread::sleep(STARTUP_POLL * 2);
    }
    false
}

/// Only the original visible-screen answer proof can enter the launch
/// answerer. A history match can explain the hold without authorizing keys.
fn launch_human_prompt(
    server: &ServerId,
    pane: &str,
    tool: ToolKind,
) -> Option<crate::watchdog::HumanPrompt> {
    let (screen, read) = deliver::prompt_hold(
        server,
        pane,
        crate::tool::InputModel::Unmodelled,
        Some(tool),
    );
    launch_prompt_read(screen.as_deref(), read, tool)
}

fn launch_prompt_read(
    screen: Option<&str>,
    read: deliver::PromptRead,
    tool: ToolKind,
) -> Option<crate::watchdog::HumanPrompt> {
    let visible =
        screen.and_then(|frame| crate::watchdog::answer_prompt(frame, tool.adapter().name));
    if visible
        .as_ref()
        .is_some_and(|prompt| prompt.trust.is_some())
    {
        return visible;
    }
    let deliver::PromptRead::Drawn(mut prompt) = read else {
        return visible;
    };
    prompt.trust = None;
    Some(prompt)
}

/// `auto_trust`'s answer for a FRESH launch's seats that get no launch turn:
/// a turnless seat has no wait of its own, and the watchdog would reach it a
/// cycle later at best. Each seat whose tool measured a trust block is read
/// until its composer is ready, its block is answered or declined through
/// [`crate::autotrust::in_wait`], another human-only prompt holds, or
/// the launch spends its [`TrustBudget`]. A resumed launch skips the watch:
/// its seats already ran in their folders, and the watchdog handles a
/// remaining block from its first sight.
fn watch_trust(
    at: Building<'_>,
    shape: &Session,
    launching: &[Launching],
    pending: &[(&Launching, LaunchTurn)],
    err: &mut impl Write,
) -> Vec<String> {
    let mut tried = Vec::new();
    let answering = crate::autotrust::on(at.dir);
    let start = Instant::now();
    let budget = TrustBudget::start(start);
    for agent in launching.iter().filter(|agent| {
        watches(
            (shape.resuming, answering),
            &agent.pane,
            agent.tool,
            pending.iter().any(|(turn, _)| turn.slot == agent.slot),
        )
    }) {
        let input = agent.tool.adapter().input;
        let mut progress = SeatWait::new(&agent.name, &agent.slot);
        let result = progress.during(": checking for a folder trust question", || {
            watched(
                || {
                    if deliver::wait_input_ready(
                        at.server,
                        &agent.pane,
                        (input.model, input.composed),
                        deliver::VoiceGate::of(at.dir, &agent.slot, Some(agent.tool)),
                        chunk_polls(input.model),
                    ) && trust_ready(at.server, agent)
                    {
                        return WatchRead::Ready;
                    }
                    if at.ended(agent) {
                        return WatchRead::Ready;
                    }
                    budget.waited();
                    let prompt = launch_human_prompt(at.server, &agent.pane, agent.tool);
                    classify(prompt, || {
                        crate::autotrust::in_wait(at.dir, at.server, &agent.slot, &agent.pane, err)
                    })
                },
                || budget.open(Instant::now()),
            )
        });
        if matches!(result, Watched::Trusted | Watched::Stopped) {
            tried.push(agent.slot.clone());
        }
    }
    tried
}

/// Whether a launch watches one seat: a FRESH launch with `auto_trust` on
/// (`launch`: resuming, answering), a seat with a pane, whose tool measured a
/// trust block, and that gets no launch turn of its own.
fn watches(launch: (bool, bool), pane: &str, tool: ToolKind, turn: bool) -> bool {
    let (resuming, answering) = launch;
    !resuming
        && answering
        && !pane.is_empty()
        && tool
            .adapter()
            .prompt
            .is_some_and(|spec| spec.trust.is_some())
        && !turn
}

/// One budget across the seat loop. Both closures of [`watched`] share it:
/// one checks before a read, the other charges a failed readiness wait.
/// The time guard only prevents new reads. A started answer always finishes.
struct TrustBudget {
    left: std::cell::Cell<u8>,
    guard: Instant,
}

impl TrustBudget {
    fn start(now: Instant) -> Self {
        Self {
            left: std::cell::Cell::new(TRUST_WAITS),
            guard: now + TRUST_GUARD,
        }
    }

    fn open(&self, now: Instant) -> bool {
        self.left.get() > 0 && now < self.guard
    }

    fn waited(&self) {
        self.left.set(self.left.get().saturating_sub(1));
    }
}

/// What a non-ready read shows: a measured trust block, handed to `answer`
/// (the in-wait answerer, asked only then); another prompt by its question;
/// or nothing yet.
fn classify(
    prompt: Option<crate::watchdog::HumanPrompt>,
    answer: impl FnOnce() -> crate::autotrust::InWait,
) -> WatchRead {
    match prompt {
        Some(asked) if asked.trust.is_some() => WatchRead::Trust(answer()),
        Some(asked) => WatchRead::Other(asked.question),
        None => WatchRead::Nothing,
    }
}

/// One read of a watched seat.
#[derive(Debug, Clone, PartialEq, Eq)]
enum WatchRead {
    /// The composer is ready or the tool has ended. There is nothing to answer.
    Ready,
    /// A measured trust block was drawn and handed to the in-wait answer.
    Trust(crate::autotrust::InWait),
    /// Another human-only prompt, by its question: the watchdog names it.
    Other(String),
    /// Neither yet: the tool is still drawing.
    Nothing,
}

/// Where a watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Ready,
    Trusted,
    Stopped,
    Other,
    Deadline,
}

/// Fold a seat's reads, in order, while `open` allows another read — pure, so
/// the budget and every ending are pinnable without a pane. `open` is asked
/// BEFORE each read and never during one: a started answer runs to its end.
/// The same other prompt on two consecutive reads ends the watch.
fn watched(mut read: impl FnMut() -> WatchRead, mut open: impl FnMut() -> bool) -> Watched {
    let mut previous: Option<String> = None;
    while open() {
        match read() {
            WatchRead::Ready => return Watched::Ready,
            WatchRead::Trust(crate::autotrust::InWait::Trusted) => return Watched::Trusted,
            WatchRead::Trust(crate::autotrust::InWait::Stop) => return Watched::Stopped,
            WatchRead::Trust(crate::autotrust::InWait::Again) | WatchRead::Nothing => {
                previous = None;
            }
            WatchRead::Other(question) => {
                if previous.as_ref() == Some(&question) {
                    return Watched::Other;
                }
                previous = Some(question);
            }
        }
    }
    Watched::Deadline
}

/// Phase 2: the gated launch-prompt deliveries, then a resume's settled mark.
fn deliver_and_settle<'a>(
    at: Building<'_>,
    shape: &Session,
    pending: Vec<(&'a Launching, LaunchTurn)>,
    tried: &mut Vec<String>,
    err: &mut impl Write,
) -> io::Result<Vec<(&'a str, String)>> {
    let mut warnings = Vec::new();
    // Past the monitors and past the lock: a vanished directory or pane takes
    // the durable failure inside `deliver_launch_turn`, whose errors are
    // swallowed, so no state is recreated and nothing panics. A concurrent
    // launch against this live session reattaches, never rebuilds.
    for (agent, turn) in pending {
        // Only a single-slot caller maps the outcome onto an exit code.
        let mut answer = crate::autotrust::InWait::Again;
        starting_line(shape, Some(&agent.name), true);
        let (outcome, warning) = SeatWait::new(&agent.name, &agent.slot).turn(|| {
            ready::launch_turn(
                (at.dir, at.server),
                (&agent.slot, &agent.pane),
                agent.tool,
                &turn.text,
                (OnHumanPrompt::Wait, Some(at.startup)),
                &mut answer,
                err,
            )
        })?;
        turn.settle(at.dir, &agent.slot, outcome);
        if at.restore.is_some()
            && let Some(warning) = warning
        {
            warnings.push((agent.name.as_str(), warning));
        }
        if answer != crate::autotrust::InWait::Again {
            tried.push(agent.slot.clone());
        }
    }

    // ---- the resume has settled ----
    // Every launch turn has ended, however it ended. The rebuild above wrote
    // no such row, so a crash before this line leaves none: without it the
    // watchdog treats the seats as it always has.
    if shape.resuming {
        let settled = crate::time::Timestamp::now().epoch().to_string();
        if crate::meta::rewrite(at.dir, crate::meta::LAUNCH_SETTLED_KEY, Some(&settled)).is_err() {
            writeln!(err, "ae: the resume's settled mark was not written.")?;
        }
    }
    Ok(warnings)
}

/// Which existing pane or window a worker split divides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneRef {
    /// The session's first pane.
    First,
    /// The pane created last.
    Last,
    /// The session's current window.
    Window,
}

/// Where a launch puts one worker seat's pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerPane {
    /// A split of an existing pane or window.
    Split { of: PaneRef, dir: Split },
    /// A window of its own, named after the seat.
    NewWindow,
}

/// Where worker `index` (0 = the first seat after main) goes in `layout`.
///
/// `lead-pair` puts the colead beside the lead and the rest in a second
/// window; `lead-solo` puts every worker in that second window; `vertical`
/// and every other layout split the session's window.
fn worker_placement(layout: &str, index: usize) -> WorkerPane {
    match (layout, index) {
        ("lead-pair", 0) => WorkerPane::Split {
            of: PaneRef::First,
            dir: Split::Horizontal,
        },
        ("lead-pair", 1) | ("lead-solo", 0) => WorkerPane::NewWindow,
        ("lead-pair" | "lead-solo", _) => WorkerPane::Split {
            of: PaneRef::Last,
            dir: Split::Vertical,
        },
        ("vertical", _) => WorkerPane::Split {
            of: PaneRef::Window,
            dir: Split::Horizontal,
        },
        _ => WorkerPane::Split {
            of: PaneRef::Window,
            dir: Split::Vertical,
        },
    }
}

/// The client row `seat` launches with, or the line its refusal prints.
///
/// The recorded client rows were re-read under the lifecycle lock: preflight
/// (or the post-lock gate for a launch without overrides) already refused
/// every unusable row, so an Invalid met here is a mid-flight hand edit — and
/// it still refuses rather than laundering toward Missing.
fn seat_client(
    session: &str,
    seat: &Seat,
    recorded: Option<&Meta>,
) -> Result<Option<String>, String> {
    let carried: Option<String> = match recorded
        .and_then(|meta| meta.roster().iter().find(|entry| entry.slot == seat.slot))
    {
        None => None,
        Some(entry) => match &entry.client {
            crate::meta::RecordedClient::Missing => None,
            crate::meta::RecordedClient::Label(label) => Some(label.clone()),
            crate::meta::RecordedClient::Invalid => {
                return Err(invalid_client_refusal(session, &seat.name, &seat.slot));
            }
        },
    };
    if let (Some(selected), Some(known)) = (seat.client_override.as_deref(), carried.as_deref())
        && selected != known
    {
        return Err(different_label_refusal(
            session,
            &seat.name,
            &seat.profile,
            known,
            selected,
        ));
    }
    if seat.client_override.is_none()
        && let Some(added) = carried.as_deref()
    {
        // A label preflight never saw: hand-added (or a concurrent
        // launch's) between preflight and this lock. It carries no R1/R4
        // proof, and this seat was composed without it — retrying
        // re-runs preflight, which honors it properly.
        return Err(format!(
            "Error: session '{session}' seat '{}' recorded client override '{added}' while this launch was starting — \
             nothing was resumed; retry the launch.",
            seat.name
        ));
    }
    // An unproven pairing honors the pane but mints no label fact: only a
    // carried row — an earlier PROVEN start's fact, republished unchanged —
    // may survive it.
    Ok(if seat.store_proven {
        seat.client_override.clone().or(carried)
    } else {
        carried
    })
}

/// The layout a resume re-applies once its spawned agents are back, if any.
///
/// Only the SPLIT layouts rebalance: a spawned agent gets its own window, so
/// window 0 gains no panes, and even-vertical would stack lead-pair's
/// side-by-side leads.
fn respawn_layout(layout: &str) -> Option<&'static str> {
    match layout {
        "lead-solo" | "lead-pair" => None,
        "vertical" => Some("even-horizontal"),
        _ => Some("even-vertical"),
    }
}

/// Create the session and its first pane; report the created pane AND the full
/// identity the SAME command printed.
///
/// There is no later capture to race: the server reads the identity while it
/// creates the session, so a replacement can never become the "proven" one.
fn new_session(server: &ServerId, name: &str, work_dir: &str) -> Option<(String, ProvenIdentity)> {
    let (succeeded, stdout) =
        transport::run_tmux_op(&argv(server, &Op::NewSession { name, work_dir }));
    let created = tmux::interpret_new_session(succeeded, &stdout)?;
    Some((
        created.pane,
        ProvenIdentity {
            server: created.server,
            session: created.session,
        },
    ))
}

/// Split `target` and report the new pane's id.
fn split(server: &ServerId, target: &str, work_dir: &str, split: Split) -> Option<String> {
    let (succeeded, stdout) = transport::run_tmux_op(&argv(
        server,
        &Op::SplitWindow {
            target,
            work_dir,
            split,
            command: &[],
        },
    ));
    interpret_pane_id(succeeded, &stdout)
}

/// Create a detached window and report its pane's id.
fn new_window(server: &ServerId, target: &str, name: &str, work_dir: &str) -> Option<String> {
    let (succeeded, stdout) = transport::run_tmux_op(&argv(
        server,
        &Op::NewWindow {
            target,
            before: false,
            name: "",
            work_dir,
            command: &[],
        },
    ));
    let pane = interpret_pane_id(succeeded, &stdout)?;
    name_agent_window(server, &pane, name);
    Some(pane)
}

/// Kill the session this launch created — the rollback's first step.
fn kill_session(server: &ServerId, name: &str) -> bool {
    // `transport` adds tmux's `=` exact-target marker. This build just created
    // the session under the lifecycle lock, so a fallible list-sessions lookup
    // would only add a way for rollback to strand it.
    transport::kill_session(server, name)
}

/// The watchdog pane, split ABOVE the events pane so the visual order stays
/// watchdog-on-top / events-below.
///
/// `no_autostart` is the operator's `AE_NO_AUTOSTART=1`: it suppresses the
/// companion for THIS launch alone, because the variable is never persisted. A
/// daemon already in the pane keeps its verdicts — the off mark is for a
/// session nothing measures, and claiming a measured one is off would be a
/// false observable.
fn start_watchdog_pane(
    shape: &Session,
    dir: &Path,
    server: &ServerId,
    anchor: &str,
    no_autostart: bool,
    recover: bool,
    err: &mut impl Write,
) -> io::Result<()> {
    if no_autostart {
        if monitor_pane(server, &shape.name, "_watchdog").is_none() {
            let _ = transport::publish_option(
                server,
                tmux::OptionScope::Session,
                &shape.name,
                tmux::WATCHDOG_STATUS_OPTION,
                &crate::theme::watchdog_off_segment(&shape.look),
            );
        }
        return Ok(());
    }
    if !recover && !watchdog_enabled_for_session(dir) {
        // Nothing will measure this session, so the cell a health segment would
        // fill says that instead of staying blank — a blank one reads like a
        // bar still filling in. The attention seed is already on the session
        // from the look, so the row is there; only the reason was missing.
        let _ = transport::publish_option(
            server,
            tmux::OptionScope::Session,
            &shape.name,
            tmux::WATCHDOG_STATUS_OPTION,
            &crate::theme::watchdog_off_segment(&shape.look),
        );
        return Ok(());
    }
    if monitor_pane(server, &shape.name, "_watchdog").is_some() {
        return Ok(());
    }
    let command = vec![dir.join("watchdog").display().to_string()];
    let (succeeded, stdout) = transport::run_tmux_op(&argv(
        server,
        &Op::SplitWindow {
            target: anchor,
            work_dir: "",
            split: Split::VerticalBefore,
            command: &command,
        },
    ));
    let unwatched = format!(
        "ae: '{}' has no watchdog; run ae watchdog start {}.",
        shape.name, shape.name
    );
    let Some(pane) = interpret_pane_id(succeeded, &stdout) else {
        return writeln!(err, "{unwatched}");
    };
    // Nobody can find a watchdog whose pane has no stamp, neither a stop nor a
    // refresh, so it does not stay.
    let scope = tmux::OptionScope::Pane;
    if !transport::publish_option(server, scope, &pane, "@ae_agent", "_watchdog") {
        use crate::watchdog_glue::{kill_created_pane, refusal_short};
        let kill = kill_created_pane(server, &pane, &shape.name, "_watchdog", err);
        let kept = match &kill {
            Ok(kill) => refusal_short(kill, &shape.name, Some("_watchdog")),
            Err(why) => Some(why.to_string()),
        };
        return match kept {
            None => writeln!(err, "{unwatched}"),
            Some(why) => writeln!(
                err,
                "ae: the watchdog pane {pane} of '{}' could not be marked and could not be removed ({why}), so an unregistered watchdog may still run there; close that pane, then run ae watchdog start {}.",
                shape.name, shape.name
            ),
        };
    }
    let label = crate::theme::agent_label("_watchdog");
    let option = crate::theme::AGENT_LABEL_OPTION;
    let _ = transport::publish_option(server, scope, &pane, option, &label);
    let _ = transport::set_pane_title(server, &pane, "ae watchdog");
    let _ = transport::run_tmux_op(&argv(server, &Op::DisablePane { pane: &pane }));
    let _ = meta::rewrite(dir, "watchdog", Some("true"));
    Ok(())
}

/// The Telegram bridge, revived if `[telegram] enabled` asks for one.
fn autostart_telegram(
    env: &Env,
    shape: &Session,
    dir: &Path,
    server: &ServerId,
    err: &mut impl Write,
) {
    let mut paths = crate::telegram::bridge::Paths::under(&env.home);
    if let Some(global) = &env.global {
        paths.config.clone_from(global);
    }
    let _ = crate::telegram_lifecycle::autostart(&paths, server, &shape.name, dir, err);
}

/// Create a detached window running `command`, and report its pane id.
fn new_window_running(
    server: &ServerId,
    target: &str,
    name: &str,
    command: &[String],
) -> Option<String> {
    let (succeeded, stdout) = transport::run_tmux_op(&argv(
        server,
        &Op::NewWindow {
            target,
            before: false,
            name,
            work_dir: "",
            command,
        },
    ));
    interpret_pane_id(succeeded, &stdout)
}

/// The pane of the monitor window stamped `agent`, if it is there.
fn monitor_pane(server: &ServerId, session: &str, agent: &str) -> Option<String> {
    transport::observe_agents(server, session)?
        .into_iter()
        .find(|pane| pane.agent == agent)
        .map(|pane| pane.pane)
}

/// The command that actually attaches to `session` on `server`.
fn attach_hint(server: &ServerId, session: &str) -> String {
    let session = format!("\"{}\"", tmux::session_target(session));
    match server {
        ServerId::Ambient => format!("tmux attach -t {session}"),
        ServerId::Selected(crate::meta::Selector::Name(name)) => {
            format!("tmux -L {} attach -t {session}", paste_safe(name))
        }
        ServerId::Selected(crate::meta::Selector::Socket(path)) => format!(
            "tmux -S {} attach -t {session}",
            paste_safe(&path.display().to_string())
        ),
    }
}

/// The command that attaches to `server` and lets tmux choose its most recent
/// session.
pub(crate) fn server_attach_hint(server: &ServerId) -> String {
    match server {
        ServerId::Ambient => "tmux attach".to_owned(),
        ServerId::Selected(crate::meta::Selector::Name(name)) => {
            format!("tmux -L {} attach", paste_safe(name))
        }
        ServerId::Selected(crate::meta::Selector::Socket(path)) => {
            format!("tmux -S {} attach", paste_safe(&path.display().to_string()))
        }
    }
}

/// `word` as it can be pasted into a shell: bare when nothing in it is
/// significant there, quoted when anything is.
fn paste_safe(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '@'));
    if plain {
        word.to_owned()
    } else {
        crate::launch::shell_quote(word)
    }
}

/// Whether an attach is already at its destination or needs a tmux focus
/// operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttachAction {
    /// The caller's pane is already in the target session.
    InPlace,
    /// Tmux must attach or switch the caller's client.
    Focus(tmux::FocusVerb),
    /// The caller is inside another tmux server and must attach explicitly.
    Hint,
}

/// Decide the attach action from already-observed facts.
fn attach_action(
    inside: bool,
    same_server: bool,
    caller_session: Option<&str>,
    target: &str,
) -> AttachAction {
    if !inside {
        AttachAction::Focus(tmux::FocusVerb::AttachSession)
    } else if !same_server {
        AttachAction::Hint
    } else if caller_session == Some(target) {
        AttachAction::InPlace
    } else {
        AttachAction::Focus(tmux::FocusVerb::SwitchClient)
    }
}

/// Attach or switch the client to `session`, unless the caller is already in
/// it, and report the exit code.
fn attach(server: &ServerId, env: &Env, session: &str, out: &mut impl Write) -> io::Result<u8> {
    attach_on(
        server,
        env.caller_server.as_ref(),
        env.inside_tmux,
        session,
        out,
    )
}

/// Focus `session` only when the caller can reach its recorded server; a
/// foreign-server caller gets an explicit attach command instead.
pub(crate) fn attach_on(
    server: &ServerId,
    caller_server: Option<&ServerId>,
    inside: bool,
    session: &str,
    out: &mut impl Write,
) -> io::Result<u8> {
    let caller_session = if inside {
        caller_server.and_then(|caller| {
            crate::doors::calling_pane_id().and_then(|pane| {
                transport::observe_viewer(caller, &pane).and_then(|viewer| viewer.session)
            })
        })
    } else {
        None
    };
    let same_server = caller_server.is_some_and(|caller| {
        let mut sockets = crate::fleet_read::SocketPaths::live();
        sockets.proven_same(caller, server)
    });
    match attach_action(inside, same_server, caller_session.as_deref(), session) {
        AttachAction::InPlace => {
            writeln!(out, "you are in '{session}'")?;
            Ok(0)
        }
        AttachAction::Focus(verb) => Ok(transport::focus(server, verb, session)),
        AttachAction::Hint => {
            writeln!(
                out,
                "Session '{session}' is on another tmux server. Attach with: {}",
                attach_hint(server, session)
            )?;
            Ok(0)
        }
    }
}

// ---------------------------------------------------------------------------
// filesystem and meta reads
// ---------------------------------------------------------------------------

/// Carry `server` as the pair the existing whole-meta build publication will
/// write. This changes only the attempt's in-memory destination.
fn set_env_server(env: &mut Env, server: &ServerId) {
    match server {
        ServerId::Ambient => {
            env.server_kind.clear();
            env.server_value.clear();
        }
        ServerId::Selected(meta::Selector::Name(name)) => {
            "name".clone_into(&mut env.server_kind);
            env.server_value.clone_from(name);
        }
        ServerId::Selected(meta::Selector::Socket(path)) => {
            "socket".clone_into(&mut env.server_kind);
            env.server_value = path.display().to_string();
        }
    }
}

/// Prove the destination does not already hold this exact name before a
/// stopped session can be rebuilt there.
fn destination_is_absent(
    server: &ServerId,
    session: &str,
    err: &mut impl Write,
) -> io::Result<bool> {
    if transport::session_exists(server, session) {
        writeln!(
            err,
            "Error: tmux session '{session}' exists but is not an ae session."
        )?;
        Ok(false)
    } else {
        // A cold destination is expected: unlike the recorded-server probe,
        // this is only a collision guard. `new-session` creates a named or
        // socket-selected server and remains the final atomic race check.
        Ok(true)
    }
}

/// Whether two existing directories canonicalise to the same path. A failed
/// canonicalisation proves nothing and therefore never establishes ownership.
#[allow(
    clippy::disallowed_methods,
    reason = "a door: legacy ownership proof canonicalises both the stamped AE_HOME and this state root — see clippy.toml"
)]
fn existing_directories_match(one: &Path, other: &Path) -> bool {
    match (std::fs::canonicalize(one), std::fs::canonicalize(other)) {
        (Ok(one), Ok(other)) => one == other,
        _ => false,
    }
}

/// Whether `path` is any node at all, LINK INCLUDED.
fn node_exists(path: &Path) -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the tombstone and meta-presence guards, which must see a dangling link as standing — see clippy.toml"
    )]
    let read = std::fs::symlink_metadata(path);
    read.is_ok()
}

/// Whether `path` resolves (following links) to a directory.
fn dir_exists(path: &Path) -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: proves a recorded origin or an existing working copy is a directory — see clippy.toml"
    )]
    let read = std::fs::metadata(path);
    read.is_ok_and(|meta| meta.is_dir())
}

/// Whether two spellings name the same directory.
fn same_directory(one: &str, other: &str) -> bool {
    match (
        canonical_directory(Path::new(one)),
        canonical_directory(Path::new(other)),
    ) {
        (Some(one), Some(other)) => one == other,
        _ => false,
    }
}

/// The recorded origin an explicit `--dir` would contradict, with the
/// directory it named: `Some` only when `dir` holds a session record whose
/// `origin` is non-empty and `requested` is an existing, different directory.
/// Every other case is no verdict, and the launch answers it as it always has.
pub(crate) fn recorded_origin_conflict(dir: &Path, requested: &str) -> Option<(String, PathBuf)> {
    let requested = canonical_directory(Path::new(requested))?;
    let recorded = meta_value(dir, "origin").filter(|value| !value.is_empty())?;
    (!same_directory(&recorded, &requested.display().to_string())).then_some((recorded, requested))
}

/// One existing directory, canonicalised.
#[allow(
    clippy::disallowed_methods,
    reason = "a door: --dir and explicit-origin resume checks resolve canonical directories — see clippy.toml"
)]
pub(crate) fn canonical_directory(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path)
        .ok()
        .filter(|resolved| dir_exists(resolved))
}

/// One meta value of the session at `dir`, or `None`.
fn meta_value(dir: &Path, key: &str) -> Option<String> {
    let bytes = meta::read_bytes(dir).ok()?;
    meta::first_value(&bytes, key).map(|value| String::from_utf8_lossy(value).into_owned())
}

/// The session directory at 0700.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Write `text` at 0600 — the same material as the pane content.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut file = std::fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

/// The RESUME'S absence verdict for `session` on `server`, and the line to
/// print when there is none.
///
/// The one place the boot-time proof is reached from a launch. `stop`, `end`
/// and `compact` keep [`transport::verify_session_absent`], whose verdict this
/// one can only WIDEN: every answer it gives beyond the strict one rests on
/// evidence ae itself wrote, and every gap in that evidence is
/// [`tmux::StopProbe::Unknown`].
pub(crate) fn resume_absence(
    server: &ServerId,
    session: &str,
    dir: &Path,
) -> (tmux::StopProbe, Option<String>) {
    judged_absence(server, transport::probe_absence(server, session), dir)
}

/// [`resume_absence`] of a read already taken, so one read answers both.
pub(crate) fn judged_absence(
    server: &ServerId,
    probe: tmux::Absence,
    dir: &Path,
) -> (tmux::StopProbe, Option<String>) {
    let evidence = crate::inventory::last_live(dir);
    let boot = crate::doors::boot_time(crate::shape::current());
    let now = crate::time::Timestamp::now().epoch();
    (
        tmux::classify_absence(probe, evidence, boot, now),
        tmux::unproven_reason(&server_label(server), probe, evidence, boot, now),
    )
}

/// How a server is named in a refusal — its socket path, or `-L <name>`.
fn server_label(server: &ServerId) -> String {
    match server {
        ServerId::Ambient => "the ambient server".to_owned(),
        ServerId::Selected(meta::Selector::Socket(path)) => path.display().to_string(),
        ServerId::Selected(meta::Selector::Name(name)) => format!("-L {name}"),
    }
}

/// Undo a launch that failed after the tmux session existed, and SAY SO.
fn rollback_launch(
    shape: &Session,
    dir: &Path,
    server: &ServerId,
    why: &str,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    starting_line(shape, None, true);
    writeln!(err, "ae: launch failed — rolling back '{}'.", shape.name)?;
    writeln!(err, "{why}")?;
    let _ = kill_session(server, &shape.name);
    rollback_dir(shape, dir, err)?;
    Ok(EXIT_FAILED)
}

/// The start row of a built session, appended under the lifecycle hold before
/// the session is handed over. `uuid` is the canonical session uuid of the
/// meta the launch published, which the seat's audit also takes.
///
/// # Errors
///
/// A published meta with no canonical session uuid: no row names the session,
/// so the launch rolls back rather than hand it over. Otherwise why the start
/// row could not be appended.
fn journal_launch_start(
    dir: &Path,
    shape: &Session,
    server: &ServerId,
    uuid: &str,
    audit: Option<&dyn LaunchAudit>,
    caller: Caller<'_>,
) -> Result<(), String> {
    if uuid.is_empty() {
        return Err("the published session meta holds no canonical session uuid".to_owned());
    }
    let reference = audit.map(LaunchAudit::reference).unwrap_or_default();
    caller::journal_start(
        dir,
        &shape.name,
        uuid,
        &caller::socket_spelling(server),
        shape.resuming,
        &reference,
        caller,
    )
}

/// The journal action of one stored profile a resume rewrote to its
/// `[profile_successors]` successor.
pub(crate) const PROFILE_SUCCESSOR_ACTION: &str = "profile-successor";

/// One `profile-successor` row per seat whose published meta now records its
/// successor, then one line saying so. The row states the stored rewrite only,
/// never that the seat started. The append comes first and every line is
/// best-effort: a failed append or a closed stderr is said where it can be and
/// stops nothing, so the launch never stops half-built here.
/// NAMED RESIDUAL: a crash between the publication and this append loses the
/// row, and the next resume finds no source to move again.
fn journal_successors(
    dir: &Path,
    launching: &[Launching],
    caller: Caller<'_>,
    err: &mut impl Write,
) {
    let actor = caller::actor_of(caller);
    for seat in launching {
        let Some(from) = seat.successor_of.as_deref() else {
            continue;
        };
        let summary = format!("stored profile rewritten {from} -> {}", seat.profile);
        let fields = crate::tracked::EventFields::new(
            crate::time::Timestamp::now(),
            &actor,
            PROFILE_SUCCESSOR_ACTION,
            &seat.name,
            "",
            "",
            "",
            &seat.slot,
            "",
            &summary,
            "",
        );
        let appended = crate::store::open(dir).append_event(&crate::tracked::event_line(&fields));
        let _ = writeln!(
            err,
            "ae: seat '{}' ({}) resumes on profile '{}', the successor of '{from}'.",
            seat.name, seat.slot, seat.profile
        );
        if let Err(why) = appended {
            let _ = writeln!(
                err,
                "Warning: could not journal the profile rewrite of seat '{}' ({why}).",
                seat.name
            );
        }
    }
}

/// The fleet feed's row of a launch handed over: `created`, or `resumed` with
/// what the session parked when it filed a parking memo. Best-effort: a row
/// the feed cannot append is a warning, never a failed launch.
fn record_fleet_launch(
    root: &Path,
    dir: &Path,
    shape: &Session,
    uuid: &str,
    caller: Caller<'_>,
    err: &mut impl Write,
) {
    let actor = caller::actor_of(caller);
    let (what, note) = if shape.resuming {
        (
            crate::fleetfeed::What::Resumed,
            crate::fleetfeed::parked_in(dir).unwrap_or_default(),
        )
    } else {
        (crate::fleetfeed::What::Created, String::new())
    };
    crate::fleetfeed::record_or_warn(
        root,
        &crate::fleetfeed::Fact {
            what,
            session: &shape.name,
            uuid,
            actor: &actor,
            note: &note,
        },
        err,
    );
}

/// The rollback of a session whose start row could not be appended, under the
/// lifecycle hold its build still holds: the session is killed, and only a
/// strict absence proof on its server lets the record go as any rollback's
/// does. Anything less keeps the record, so the stop the line names can find
/// the session.
fn rollback_unjournaled(
    shape: &Session,
    dir: &Path,
    server: &ServerId,
    why: &str,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    starting_line(shape, None, true);
    let name = &shape.name;
    let killed = kill_session(server, name);
    let unresolved = match (killed, transport::verify_session_absent(server, name)) {
        (_, tmux::StopProbe::Absent) => None,
        (false, _) => Some("the kill failed"),
        (true, tmux::StopProbe::Present) => Some("it is still listed"),
        (true, tmux::StopProbe::Unknown) => Some("its server could not be read"),
    };
    if let Some(unresolved) = unresolved {
        writeln!(
            err,
            "ae: launch failed — the start of '{name}' could not be journaled ({why}), and the rollback could not confirm it stopped ({unresolved}). Stop it with: ae stop {name}"
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(
        err,
        "ae: launch failed — the start of '{name}' could not be journaled ({why}); the rollback stopped it: verified gone on its server."
    )?;
    rollback_dir(shape, dir, err)?;
    Ok(EXIT_FAILED)
}

/// Remove the session directory — but ONLY when this attempt created it.
fn rollback_dir(shape: &Session, dir: &Path, err: &mut impl Write) -> io::Result<()> {
    let Some(root) = dir.parent().map(|p| p.display().to_string()) else {
        return Ok(());
    };
    if !shape.dir_created {
        writeln!(
            err,
            "ae: session state KEPT — it predates this attempt; retry with 'ae {}'.",
            shape.name
        )?;
        return Ok(());
    }
    if !name::is_direct_child(&root, &dir.display().to_string()) {
        writeln!(
            err,
            "ae: session state KEPT — '{}' is not a direct child of {root}; refusing to delete.",
            dir.display()
        )?;
        return Ok(());
    }
    if let Err(why) = crate::teardown::detach_session(dir) {
        return writeln!(
            err,
            "ae: session state cleanup failed for '{}' ({why}).",
            dir.display()
        );
    }
    writeln!(
        err,
        "ae: session state removed — this launch created it; nothing left to reattach to."
    )
}

/// A recursive copy of `from` into `to`, minus one thing.
///
/// # Errors
///
/// The first entry that could not be copied.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(to)?;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the --copy mode's recursive copy of the caller's working tree — see clippy.toml"
    )]
    let entries = std::fs::read_dir(from)?;
    for entry in entries {
        let entry = entry?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: classifies each entry of the tree being copied — see clippy.toml"
        )]
        let kind = std::fs::symlink_metadata(&source)?;
        if kind.is_symlink() {
            let link = std::fs::read_link(&source)?;
            let _ = std::fs::remove_file(&target);
            std::os::unix::fs::symlink(link, &target)?;
        } else if kind.is_dir() {
            copy_tree(&source, &target)?;
            std::fs::set_permissions(&target, kind.permissions())?;
        } else if kind.is_file() {
            std::fs::copy(&source, &target)?;
            std::fs::set_permissions(
                &target,
                std::fs::Permissions::from_mode(kind.permissions().mode()),
            )?;
        }
        // Anything else — a fifo, a socket, a device — is deliberately skipped:
        // it is not project content, and recreating one needs `mknod`.
    }
    Ok(())
}

/// Cap `events.jsonl` to its newest lines on resume. A seat whose meta still
/// holds a live effort record keeps the journal evidence its episode stands on
/// ([`crate::effort::retained`]), or the resume that keeps the record would
/// fold a journal that no longer proves it and hold in doubt for good. The
/// state of open requests and relays stays too
/// ([`crate::session::trimhold`]), and a trim that held such a record back says
/// so once on the process error stream. The evidence of busy steers stays as
/// well, under no cap and without a notice ([`crate::session::trimhold::steers`]).
fn trim_events(dir: &Path) {
    if let Some(line) = trim_journal(dir) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

/// Trim the journal of the session at `dir`; the line a published trim says of
/// what it held back, if it did.
fn trim_journal(dir: &Path) -> Option<String> {
    // An absent meta holds no effort record. Any other failed read leaves no
    // telling which records the cut must keep proving, and retention is a
    // best effort step: skip it.
    let bytes = match meta::read_bytes(dir) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return None,
    };
    let parsed = Meta::parse(&String::from_utf8_lossy(&bytes));
    let live: Vec<crate::effort::Live<'_>> = parsed
        .roster()
        .iter()
        .filter_map(|seat| match crate::effort::stored(&bytes, &seat.slot) {
            crate::effort::Stored::Present(record) => Some(crate::effort::Live {
                slot: &seat.slot,
                agent: &seat.name,
                episode: record.episode,
            }),
            crate::effort::Stored::Absent | crate::effort::Stored::Damaged(_) => None,
        })
        .collect();
    let seats: Vec<(&str, String)> = parsed
        .roster()
        .iter()
        .map(|seat| (seat.slot.as_str(), seat.reference()))
        .collect();
    let name = dir
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    let session = crate::events::SessionKey::new(name, parsed.session_id().unwrap_or_default());
    let root = dir.parent().and_then(Path::parent);
    let now = crate::time::Timestamp::now().epoch();
    let mut said = None;
    let store = crate::store::open(dir);
    // The draft guard comes before the journal's lock and stays until the cut
    // journal is published, so no waiting copy appears or moves in between.
    let guard = steered(&store).then(|| store.draft_mutation(Duration::ZERO));
    let copies: Option<std::collections::BTreeSet<String>> = match &guard {
        Some(Ok(_)) => store.draft_copies().ok().map(|copies| {
            let digests = copies.iter().map(|copy| crate::install::sha256_hex(copy));
            digests.collect()
        }),
        _ => None,
    };
    let published = store.retain_events_holding(
        EVENTS_KEEP,
        crate::restore::pins_clean_stop,
        |dropped, window| {
            let mut held = crate::effort::retained(dropped, window, session, &live);
            held.resize(dropped.len(), false);
            for (keep, line) in held.iter_mut().zip(dropped) {
                *keep = *keep
                    || standing_notice(root, line, now)
                    || dialog_receipt_stands(root, line)
                    || recent_wake_claim(line, now);
            }
            let steers =
                crate::session::trimhold::steers(dropped, window, session, copies.as_ref());
            for (keep, steer) in held.iter_mut().zip(steers) {
                *keep |= steer;
            }
            let logins = crate::watchdog::login::retained(dropped, window, session, &seats);
            for (keep, login) in held.iter_mut().zip(logins) {
                *keep |= login;
            }
            let state =
                crate::session::trimhold::hold(dropped, window, &held, session, EVENTS_HOLD_MAX);
            for (keep, mark) in held.iter_mut().zip(&state.marks) {
                *keep = *keep || *mark;
            }
            let notice = state.notice(EVENTS_HOLD_MAX);
            // Task history only spends what the operational hold left: the
            // requests that survive are exactly the ones above.
            let budget = EVENTS_HOLD_MAX.saturating_sub(state.kept);
            let tasks = crate::taskrec::hold(dropped, window, &held, session, budget);
            let history = tasks.iter().filter(|mark| **mark).count();
            for (keep, mark) in held.iter_mut().zip(&tasks) {
                *keep = *keep || *mark;
            }
            let note = format!("{history} record(s) of task history");
            said = match (notice, history) {
                (notice, 0) => notice,
                (None, _) => Some(format!(
                    "ae: resume kept {note} that the trim would have cut"
                )),
                (Some(earlier), _) => Some(format!("{earlier}; it also kept {note}")),
            };
            held
        },
    );
    drop(guard);
    said.filter(|_| published)
}

/// Whether `store`'s journal may hold a busy steer
/// ([`crate::session::trimhold::steered`]), read without its lock: only then does
/// a trim ask for the draft guard. A marker appended after this read finds the
/// copies unknown, and stays.
fn steered(store: &crate::store::SessionStore) -> bool {
    let crate::store::SourceRead::Ready(bytes) = store.events_source() else {
        return false;
    };
    crate::session::trimhold::steered(&String::from_utf8_lossy(&bytes))
}

/// [`trim_events`], answering the notice line instead of writing it.
#[cfg(test)]
pub(crate) fn trim_notice_probe(dir: &Path) -> Option<String> {
    trim_journal(dir)
}

/// A row can still select yesterday's slot for up to one local day. The
/// server's offset can move from +14:59 to -14:59 between booking and restart.
/// Keep both kinds of spend for that whole span, rounded up to 54 hours.
/// Keeping just the latest per row would lose a repeated hour at fall-back.
fn recent_wake_claim(line: &str, now: i64) -> bool {
    const HORIZON: i64 = 54 * 3_600;
    crate::events::Event::parse_line(line).is_ok_and(|event| {
        now.saturating_sub(event.ts.epoch()) <= HORIZON
            && event.reference.as_deref().is_some_and(|reference| {
                crate::watchdog::schedwake::spent(std::slice::from_ref(&event), reference)
            })
    })
}

/// Whether `line` is a vendor block notice receipt, or the event that this
/// session's seat drew a block, whose block still stands, or a reset expiry
/// receipt that still prevents a duplicate notice, or, by action alone, a
/// refused owner relay or its receipt.
fn standing_notice(root: Option<&Path>, line: &str, now: i64) -> bool {
    use crate::session::chatasks::{TOLD, WAITING};
    if !line.contains(crate::vendorblock::NOTICE_ACTION)
        && !line.contains(crate::vendorblock::WRITTEN_ACTION)
        && !line.contains(crate::quota::action::RESET_EXPIRY)
        && !line.contains("relay-cap-")
    {
        return false;
    }
    crate::events::Event::parse_line(line).is_ok_and(|event| {
        crate::quota::reset_expiry_receipt_stands(&event, now)
            || matches!(event.action.as_str(), WAITING | TOLD)
            || ((event.action == crate::vendorblock::NOTICE_ACTION
                || event.action == crate::vendorblock::WRITTEN_ACTION)
                && root
                    .zip(event.reference.as_deref())
                    .is_some_and(|(root, reference)| {
                        crate::vendorblock::notice_stands(root, reference, now)
                    }))
    })
}

/// Whether `line` is a dialog-stuck lead notice receipt whose source episode
/// still stands, or whose source cannot be read or classified: an unreadable
/// source proves no close. It is dropped when it is damaged, when the source
/// journal reads and that episode is closed or absent, and when the census of
/// names succeeds and no session records the receipt's source uuid. The
/// source is found by its uuid, so a renamed orchestrator is still found; a
/// session meta that cannot be read or names no usable id keeps it too.
fn dialog_receipt_stands(root: Option<&Path>, line: &str) -> bool {
    if !line.contains(crate::dialog::NOTICE_ACTION) {
        return false;
    }
    let Ok(event) = crate::events::Event::parse_line(line) else {
        return false;
    };
    let Some((uuid, episode)) = crate::dialog::receipt_source(&event) else {
        return false;
    };
    let Some(root) = root else {
        return true;
    };
    let names = match crate::lifecycle::census(root) {
        Ok(names) => names.unwrap_or_default(),
        Err(_) => return true,
    };
    let sessions = crate::lifecycle::sessions_dir(root);
    // A meta that cannot be read, or names no usable id, cannot prove it is
    // not the source: without a match it keeps the receipt.
    let mut doubt = false;
    for name in names {
        let dir = sessions.join(&name);
        let Ok(bytes) = crate::meta::read_bytes(&dir) else {
            doubt = true;
            continue;
        };
        let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        let Some(id) = meta
            .session_id()
            .filter(|id| crate::events::is_session_id(id))
        else {
            doubt = true;
            continue;
        };
        if id != uuid {
            continue;
        }
        let events = match crate::store::open(&dir).events_source() {
            crate::store::SourceRead::Absent => Vec::new(),
            crate::store::SourceRead::Ready(bytes) => crate::event_text::read_lines(&bytes)
                .into_iter()
                .filter_map(|line| {
                    crate::events::Event::parse_line(&String::from_utf8_lossy(line)).ok()
                })
                .collect(),
            crate::store::SourceRead::Invalid(_) | crate::store::SourceRead::Unreadable(_) => {
                return true;
            }
        };
        let key = crate::events::SessionKey::new(&name, uuid);
        return crate::dialog::open_episode(&events, key, crate::watchdog::MAIN_SLOT)
            .is_some_and(|open| open.id == episode);
    }
    doubt
}

/// One spawned seat recovered from a resuming session's own meta.
struct Spawned {
    slot: String,
    name: String,
    profile: String,
    /// The recorded `client.<slot>` carried forward, if the seat records one:
    /// a `spawn --using profile@client` writes it, and it decides which
    /// account the restored seat runs. A carried label is evidence, and an
    /// Invalid row refuses rather than laundering toward Missing.
    client: Option<String>,
    binary: String,
    harness_session: String,
    config_home: Option<String>,
    config_home_base: Option<String>,
    /// The recorded profile this seat leaves for its `[profile_successors]`
    /// successor on this resume; `profile` then names the successor.
    successor_of: Option<String>,
}

/// The launch command of one restored spawned seat, resolved through the
/// client it RECORDED — the one resolution both the pre-create lexing and the
/// restore take, so neither can start a seat on its profile's default account.
///
/// `Ok(None)` is a profile this machine does not configure: the seat is kept
/// verbatim, as it always was.
///
/// # Errors
///
/// The refusal line: a recorded client no `[clients]` row names now, a command
/// that is not one simple command, or an expansion that refuses.
fn spawned_command(
    cfg: &IdentityConfig,
    entry: &Spawned,
    home: Option<&Path>,
) -> Result<Option<config::ResolvedCommand>, String> {
    let Some(label) = entry.client.as_deref() else {
        return cfg
            .command(&entry.profile, home)
            .map_err(|why| why.to_string());
    };
    match cfg.command_with_client(&entry.profile, label, home) {
        Ok(resolved) => Ok(Some(resolved.command)),
        Err(config::OverrideError::UnknownProfile) => Ok(None),
        Err(config::OverrideError::UnknownClient) => Err(format!(
            "Error: seat '{}' ({}) recorded client override '{label}' but no [clients] row names it now — \
             restore the '{label}' client, or end the session (ae end <name> --keep-history).",
            entry.name, entry.slot
        )),
        Err(config::OverrideError::ProfileNotSimple(why)) => Err(format!(
            "Error: seat '{}' ({}) — profile '{}' refused — {why}. Nothing was resumed.",
            entry.name, entry.slot, entry.profile
        )),
        Err(config::OverrideError::Refused(why)) => Err(why.to_string()),
    }
}

/// The `spawned.<n>` seats a resuming session's meta records, in slot order.
///
/// Both callers resume-gate this: a fresh launch never asks. An unreadable
/// meta therefore refuses — an empty list would rebuild without the spawned
/// seats and drop their seat, dir and transcript rows for good.
///
/// # Errors
///
/// An unreadable meta, or an Invalid recorded client row with its remedy —
/// the meta rewrite would otherwise launder it.
fn spawned_entries(
    dir: &Path,
    session: &str,
    launch: Option<&IdentityConfig>,
    judged: &[JudgedSpawned],
) -> Result<Vec<Spawned>, String> {
    spawned_snapshot(dir, session, launch, judged).map(|snapshot| snapshot.entries)
}

/// Roster, raw folder rows and launch identities from one locked resume read.
struct SpawnedSnapshot {
    entries: Vec<Spawned>,
    bytes: Vec<u8>,
    parsed: Meta,
}

fn spawned_snapshot(
    dir: &Path,
    session: &str,
    launch: Option<&IdentityConfig>,
    judged: &[JudgedSpawned],
) -> Result<SpawnedSnapshot, String> {
    let bytes = meta::read_bytes(dir)
        .map_err(|why| format!("cannot read the meta to restore spawned seats: {why}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let parsed = Meta::parse(&text);
    meta::check_composed_roster(&bytes, &parsed)?;
    // An UNLABELED seat's move is decided here, from the meta read under the
    // lock and the identity its command resolves from. A LABELED seat's move
    // is the one its pre-lock judgement made, on the authority that judged its
    // command, and only while the seat still records the profile it moved off.
    let moved = spawned_successors(
        dir,
        &bytes,
        session,
        crate::doors::home().as_deref(),
        launch,
    );
    let mut out: Vec<Spawned> = Vec::new();
    for entry in parsed
        .roster()
        .iter()
        .filter(|entry| entry.slot.starts_with("spawned."))
    {
        let client = match &entry.client {
            crate::meta::RecordedClient::Missing => None,
            crate::meta::RecordedClient::Label(label) => Some(label.clone()),
            crate::meta::RecordedClient::Invalid => {
                return Err(invalid_client_refusal(session, &entry.name, &entry.slot));
            }
        };
        meta::retained_composed_seat(&bytes, &entry.slot)?;
        let mut spawned = Spawned::of(entry, client);
        if spawned.profile.contains(':')
            && !judged
                .iter()
                .any(|held| held.identity == spawned.identity())
        {
            return Err(format!(
                "composed seat {} changed during recovery",
                spawned.name
            ));
        }
        let target = if spawned.client.is_some() {
            judged
                .iter()
                .find(|held| {
                    held.identity.slot == entry.slot
                        && held.moved_from.as_deref() == Some(spawned.profile.as_str())
                })
                .map(|held| held.identity.profile.clone())
        } else {
            moved
                .iter()
                .find(|(slot, _)| *slot == entry.slot)
                .map(|(_, target)| target.clone())
        };
        if let Some(target) = target {
            spawned.successor_of = Some(std::mem::replace(&mut spawned.profile, target));
        }
        out.push(spawned);
    }
    out.sort_by_key(|entry| {
        entry
            .slot
            .rsplit_once('.')
            .and_then(|(_, index)| index.parse::<u32>().ok())
            .unwrap_or(u32::MAX)
    });
    Ok(SpawnedSnapshot {
        entries: out,
        bytes,
        parsed,
    })
}

/// The `spawned.<n>` seats of the stopped session at `dir` (meta `bytes`) that
/// move to their `[profile_successors]` successor, as `(slot, successor)`:
/// the ONE per-session reading `ae list` shows, filtered to spawned seats.
/// `launch` is the identity the restore resolves an unlabeled seat from.
fn spawned_successors(
    dir: &Path,
    bytes: &[u8],
    session: &str,
    home: Option<&Path>,
    launch: Option<&IdentityConfig>,
) -> Vec<(String, String)> {
    let held = crate::run::pair_judge::HeldIdentity {
        launch,
        authority: None,
    };
    crate::run::pair_judge::recorded_seat_successors(dir, bytes, session, home, held)
        .into_iter()
        .filter(|(slot, _)| slot.starts_with("spawned."))
        .collect()
}

/// Every recorded fact of one spawned seat a judgement of its client is bound
/// to: a row that differs in any of them after the judgement is another seat.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SpawnedIdentity {
    slot: String,
    name: String,
    profile: String,
    client: Option<String>,
    binary: String,
    config_home: Option<String>,
    config_home_base: Option<String>,
}

impl Spawned {
    /// The seat roster row `entry` names, its client row already read.
    fn of(entry: &meta::RosterEntry, client: Option<String>) -> Self {
        Self {
            slot: entry.slot.clone(),
            name: entry.name.clone(),
            profile: entry.profile.clone().unwrap_or_default(),
            client,
            binary: entry.binary.clone().unwrap_or_default(),
            harness_session: entry.harness_session.clone().unwrap_or_else(|| {
                if entry
                    .profile
                    .as_deref()
                    .is_some_and(|word| word.contains(':'))
                {
                    PENDING.to_owned()
                } else {
                    String::new()
                }
            }),
            config_home: entry.config_home.record_value(),
            config_home_base: entry.config_home_base.record_value(),
            successor_of: None,
        }
    }

    fn identity(&self) -> SpawnedIdentity {
        SpawnedIdentity {
            slot: self.slot.clone(),
            name: self.name.clone(),
            profile: self.profile.clone(),
            client: self.client.clone(),
            binary: self.binary.clone(),
            config_home: self.config_home.clone(),
            config_home_base: self.config_home_base.clone(),
        }
    }
}

/// A labeled spawned seat as the pre-lock judgement left it: the identity it
/// judged and the command that seat may run — `None` for a profile the
/// recorded global config does not define, which keeps the seat verbatim and
/// starts nothing.
#[derive(Debug, Clone)]
struct JudgedSpawned {
    identity: SpawnedIdentity,
    command: Option<config::ResolvedCommand>,
    /// The recorded profile this seat moves off for the successor its identity
    /// and command name, judged on the same authority; `None` when it stays.
    moved_from: Option<String>,
}

/// The refusal for a session whose labeled spawned seat has no global config
/// to resolve its recorded client in — the only config its pair was approved
/// by. An unavailable config is not an absent profile: nothing is assumed.
fn unavailable_authority_refusal(session: &str, entry: &meta::RosterEntry, why: &str) -> String {
    format!(
        "Error: session '{session}' seat '{}' ({}) records a client override, but {why} — \
         restore the session's global config, or end the session (ae end {session} --keep-history). Nothing was resumed.",
        entry.name, entry.slot
    )
}

/// Judge every labeled `spawned.<n>` row of the meta at `dir` against the
/// session's recorded GLOBAL identity: the recorded client must still be a
/// global `[clients]` row (else the removed-client refusal, ahead of any
/// missing profile); a profile the global config lacks keeps the seat
/// unstarted; any other pair passes the launch's adapter gate, the recorded
/// store re-take and the recorded harness. Unlabeled rows are not judged.
///
/// A meta that does not read judges nothing: the restore then refuses every
/// labeled row as unjudged, and the existing restore refusal names the meta.
fn judge_spawned_labels(
    dir: &Path,
    session: &str,
    home: Option<&Path>,
) -> Result<Vec<JudgedSpawned>, SeatOverrideRefusal> {
    let Ok(bytes) = meta::read_bytes(dir) else {
        return Ok(Vec::new());
    };
    let parsed = Meta::parse(&String::from_utf8_lossy(&bytes));
    meta::check_composed_roster(&bytes, &parsed).map_err(SeatOverrideRefusal::Failed)?;
    let mut judged = Vec::new();
    let mut labeled = Vec::new();
    for entry in parsed.roster().iter().filter(|row| is_labeled_spawned(row)) {
        if entry
            .profile
            .as_deref()
            .is_some_and(|word| word.contains(':'))
        {
            // Bind the record now. Recheck authority before pane creation and exec.
            judged.push(JudgedSpawned {
                identity: Spawned::of(entry, entry.client.record_value()).identity(),
                command: None,
                moved_from: None,
            });
        } else {
            labeled.push(entry);
        }
    }
    let Some(first) = labeled.first() else {
        return Ok(judged);
    };
    let cfg = global_authority(&bytes).map_err(|why| {
        SeatOverrideRefusal::Failed(unavailable_authority_refusal(session, first, &why))
    })?;
    let known = known_names(&cfg);
    // The move is decided on the SAME authority that judges the command the
    // seat then runs: one read, one proof.
    let held = crate::run::pair_judge::HeldIdentity {
        launch: None,
        authority: Some(&cfg),
    };
    let moved = crate::run::pair_judge::recorded_seat_successors(dir, &bytes, session, home, held);

    for entry in labeled {
        // The recorded seat keeps its own judgement first: every refusal it
        // owes stands whether or not a successor would move it.
        let Some(kept) = spawned_judgement(session, &cfg, entry, home, &known)? else {
            continue;
        };
        let Some((_, target)) = moved.iter().find(|(slot, _)| *slot == entry.slot) else {
            judged.push(kept);
            continue;
        };
        let mut moved_entry = entry.clone();
        moved_entry.profile = Some(target.clone());
        match spawned_judgement(session, &cfg, &moved_entry, home, &known)? {
            Some(mut seat) if seat.command.is_some() => {
                seat.moved_from.clone_from(&entry.profile);
                judged.push(seat);
            }
            _ => judged.push(kept),
        }
    }
    Ok(judged)
}

/// One labeled spawned seat's judgement for the resume: the ONE per-seat
/// judgement ([`crate::run::pair_judge::judge_spawned_label`]), with the
/// restore identity keyed off the label it records.
fn spawned_judgement(
    session: &str,
    cfg: &IdentityConfig,
    entry: &meta::RosterEntry,
    home: Option<&Path>,
    known: &(String, String),
) -> Result<Option<JudgedSpawned>, SeatOverrideRefusal> {
    Ok(
        crate::run::pair_judge::judge_spawned_label(session, cfg, entry, home, known)?.map(
            |judged| JudgedSpawned {
                identity: Spawned::of(entry, Some(judged.label)).identity(),
                command: judged.command,
                moved_from: None,
            },
        ),
    )
}

/// The command a restored spawned seat runs. A labeled seat runs ONLY what its
/// pre-lock judgement allowed, and only while its recorded facts are the ones
/// judged; an unlabeled seat resolves as it always did. A label added, dropped
/// or changed — or any judged fact moved — between the judgement and this read
/// refuses: no unjudged resolution of a labeled seat ever runs.
///
/// # Errors
///
/// The refusal line: a stale or missing judgement, or [`spawned_command`]'s.
fn restored_command(
    dir: &Path,
    cfg: &IdentityConfig,
    entry: &Spawned,
    judged: &[JudgedSpawned],
    session: &str,
    home: Option<&Path>,
) -> Result<Option<config::ResolvedCommand>, String> {
    if entry.profile.contains(':') {
        let bytes = meta::read_bytes(dir).map_err(|why| why.to_string())?;
        meta::raw_composed_seat(&bytes, &entry.slot)?;
        let proof = crate::run::composed::restore(&bytes, &entry.slot, home)
            .and_then(|proof| {
                proof.filter(|proof| proof.request.word() == entry.profile)
                    .ok_or_else(|| "seat identity changed".to_owned())
            })
            .map_err(|why| format!(
                "holding {} ({}): {why}. Stop, restore authority and resume, or retire the worker and spawn again.",
                entry.name, entry.profile
            ))?;
        return Ok(Some(proof.request.interactive().clone()));
    }
    let held = judged.iter().find(|held| held.identity.slot == entry.slot);
    match (&entry.client, held) {
        (None, None) => spawned_command(cfg, entry, home),
        (Some(_), Some(held)) if held.identity == entry.identity() => Ok(held.command.clone()),
        _ => Err(format!(
            "Error: session '{session}' seat '{}' ({}) changed its recorded client identity while this launch was starting — \
             nothing was resumed; retry the launch.",
            entry.name, entry.slot
        )),
    }
}

/// What the capture pass needs from each launched agent.
fn launching_capture(launching: &[Launching], resuming: bool) -> Vec<capture::Target> {
    launching
        .iter()
        .filter(|agent| !agent.pane.is_empty())
        .filter(|agent| agent.tool.adapter().capture.is_needed())
        // On a resume, only the slots still `pending` are re-captured: capture
        // is post-launch and may have failed a previous attempt, and without a
        // retry those slots stay pending forever.
        .filter(|agent| !resuming || agent.session_id == PENDING)
        .map(|agent| capture::Target {
            slot: agent.slot.clone(),
            tool: agent.tool,
            pane: agent.pane.clone(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// what the pane surfaces borrow
// ---------------------------------------------------------------------------

/// Only sessions this pass launched. An absent observation proves no death.
pub(crate) fn login_seats(
    dir: &Path,
    name: &str,
    launched: &str,
    missing: &mut Vec<(String, String)>,
) -> Option<()> {
    use deliver::PaneLiveness;
    let server = recorded_server_resolved(dir)?;
    let bytes = meta::read_bytes(dir).ok()?;
    let parsed = Meta::parse(std::str::from_utf8(&bytes).ok()?);
    let panes = transport::observe_watch_panes(&server, name)?;
    parsed.roster().first()?;
    for seat in parsed.roster() {
        let agent = &seat.name;
        if !config::is_agent_name(agent) {
            return None;
        }
        if meta::composed_held(&bytes, &seat.slot) {
            let reason = if meta::raw_composed_seat(&bytes, &seat.slot).is_err() {
                "incomplete composed record"
            } else {
                "composed worker held"
            };
            missing.push((format!("{name}/{agent}"), reason.into()));
            continue;
        }
        let mut why = "start not proven".to_owned();
        if let Some(p) = panes.iter().find(|p| p.slot.as_ref() == Some(&seat.slot)) {
            let live = deliver::observe_pane_liveness(&server, dir, &p.pane_id, &seat.slot);
            let cmd = &p.current_command;
            let start = ready::pane_start(cmd, seat.binary.as_deref().unwrap_or(""), launched);
            // The shell can be a live wrapper. Recheck that it did not just
            // turn into the launcher between the list and the descendant proof.
            let wrapper = crate::watchdog::command_is_shell(cmd)
                && transport::observe_pane_probe(&server, &p.pane_id)
                    .is_some_and(|q| q.command == *cmd);
            let busy = start == ready::Start::Started || wrapper;
            if live == PaneLiveness::Alive && busy && !crate::shape::is_launcher(cmd) {
                continue;
            }
            if live == PaneLiveness::Dead {
                let frame = transport::capture_pane(&server, &p.pane_id).unwrap_or_default();
                frame
                    .lines()
                    .map(str::trim_end)
                    .rfind(|s| s.starts_with("ae: ") && *s != crate::run::RESUMING)
                    .unwrap_or("tool ended or never started")
                    .clone_into(&mut why);
            }
        }
        missing.push((format!("{name}/{agent}"), why));
    }
    Some(())
}

/// The tmux server the session at `dir` records, or the ambient one.
#[must_use]
pub fn recorded_server(dir: &Path) -> ServerId {
    let Ok(bytes) = meta::read_bytes(dir) else {
        return ServerId::Ambient;
    };
    match Meta::parse(&String::from_utf8_lossy(&bytes)).server_selector() {
        ServerSelector::Positive(selector) => ServerId::Selected(selector),
        ServerSelector::Missing | ServerSelector::Ambiguous => ServerId::Ambient,
    }
}

/// The refusal a lifecycle caller prints for a record whose server pointer does
/// not point — spelled once, because three commands share it and a message that
/// does not name the ROWS leaves an operator with nothing to fix.
pub const AMBIGUOUS_SERVER: &str = "records a tmux server ae cannot resolve — its meta rows 'tmux_server_kind' / 'tmux_server' do not name exactly one server";

/// The tmux server the session at `dir` records, REFUSING an ambiguous record.
#[must_use]
pub fn recorded_server_resolved(dir: &Path) -> Option<ServerId> {
    let Ok(bytes) = meta::read_bytes(dir) else {
        return Some(ServerId::Ambient);
    };
    match Meta::parse(&String::from_utf8_lossy(&bytes)).server_selector() {
        ServerSelector::Positive(selector) => Some(ServerId::Selected(selector)),
        ServerSelector::Missing => Some(ServerId::Ambient),
        ServerSelector::Ambiguous => None,
    }
}

/// A sibling session's meta directory, given one session's.
#[must_use]
pub fn sibling_session_dir(dir: &Path, session: &str) -> PathBuf {
    dir.parent()
        .map_or_else(|| PathBuf::from(session), |root| root.join(session))
}

/// Every ae session currently running on the same server as the one at `dir`.
#[must_use]
pub fn running_ae_sessions(dir: &Path) -> Vec<String> {
    use crate::inventory::Discovery as _;
    let server = recorded_server(dir);
    transport::Tmux
        .enumerate(&server)
        .map(|found| {
            found
                .into_iter()
                .filter(|session| session.marker.is_some())
                .map(|session| session.name)
                .collect()
        })
        .unwrap_or_default()
}

/// A path as the raw bytes the git leg takes — one `OsStr` argv element, so a
/// non-UTF-8 working tree survives intact and there is nothing to inject.
fn path_bytes(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt as _;
    path.as_os_str().as_bytes()
}

/// What `--from`'s preflight proved about the parent archive.
pub struct FromProof {
    /// The canonical archive UUID.
    pub id: String,
    /// Its handover count, as the preflight printed it.
    pub handover: String,
    /// Its pending count.
    pub pending: String,
}

/// Prove the archive `raw_uuid` names is inheritable, BEFORE any side effect.
///
/// # Errors
///
/// The refusal, ready for stderr.
fn from_preflight(root: &Path, raw_uuid: &str) -> Result<FromProof, String> {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = crate::archive::from::run(root, raw_uuid, &mut out, &mut err)
        .map_err(|why| format!("Error: the archive preflight could not run ({why})."))?;
    if code != 0 {
        return Err(String::from_utf8_lossy(&err).trim_end().to_owned());
    }
    let proof = String::from_utf8_lossy(&out).trim_end().to_owned();
    let mut fields = proof.split('\t');
    Ok(FromProof {
        id: fields.next().unwrap_or_default().to_owned(),
        handover: fields.next().unwrap_or_default().to_owned(),
        pending: fields.next().unwrap_or_default().to_owned(),
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a fixture builds and inspects a real directory; the capability boundary is \
              about what PRODUCT code may reach"
)]
mod tests;
