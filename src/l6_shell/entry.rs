//! The product's ENTRY: the ambient facts an invocation carries, and the
//! dispatch every word is routed by.

use std::path::PathBuf;

use crate::inventory::ServerId;
use crate::meta::Selector;

/// The config `ae` writes on a first run. `config.sample` in the repo is its
/// byte-identical copy, pinned by `config_sample_is_the_seeded_config_byte_for_byte`.
pub const DEFAULT_CONFIG: &str = concat!(
    r##"# ae config — auto-created on first run, yours to edit. Also mirrored in the repo as
# config.sample. INI-style: [section] headers, key = value, "#" starts a comment.
# Run `ae init` to discover installed harnesses and propose a smaller starting roster.
# New sessions read this whole file. Stopping + resuming an existing session (ae stop <name>;
# ae <name>) relaunches its preserved agents with their CURRENT command + [prompt] — but the
# roster (main/workers), layout, and watchdog stay pinned in session meta, so edits to those
# take effect for NEW sessions only. (ae doctor --refresh regenerates the on-disk session
# helpers + workspace.md after you upgrade ae; it changes neither running agents nor config.)

[clients]
# A CLIENT names one installed CLI executable. Profiles below build model flags and permissions
# on these names. `ae init` keeps one no-op client alias per executable it finds on PATH.
# Add `config_home=$HOME/<dir>` to a SECOND Claude or Codex client to give it an independent
# login and conversation store; see docs/getting-started/config.md. Do not add config_home to
# the default client.
claude = claude
codex = codex
grok = grok
agy = agy
opencode = opencode
gemini = gemini
muse = muse

[profiles]
# Register any CLI tool as a PROFILE: profile = "the shell command that launches it". A
# profile is a reusable launch recipe, not an identity: an agent IS its NAME, bound to a
# profile in [roster] below. The command must be ONE simple command (env assignments plus
# one argv; no ; | & # redirections or $(…) outside quotes) — ae refuses anything else.
# Most names carry the model, its version and the effort, so the running model is legible
# at a glance. STRICT pins (never --model best, never a family alias): a named profile must
# not silently run a different model, or the name lies and the model-drift alarm is blind.
# These seeded profiles are the set of this release, not a promise about what your account
# serves. Which profile fills which role is your spend policy (see [prompt] below); check
# each pin against what your harnesses serve today.
"##,
    crate::seeds::seed_lines!(),
    r##"
[roster]
# The agents promised to launch: name = profile. The NAME is the identity of the agent — it is
# addressed as <name> in the session and <session>:<name> across sessions; the profile is
# metadata (`ae list` shows it). Every seat in main/workers below must be bound here — ae
# refuses the launch otherwise and lists every violation. A name bound here but not seated
# is legal: `ae <session> use <name>` starts it as main instead. Spawn on demand with:
# spawn <name> --using <profile> [prompt].
# The orchestrator seat: a strong model at medium effort is recommended when it decides and
# coordinates for you, and the first-run default is one. Bind a cheaper profile only when
# the seat merely shows status and passes messages on.
lead = fable52h
orchestrator = sol62orch

[workspace]
# main = the standing main seat (a [roster] NAME). workers = comma-separated [roster] names
# launched at start; the first-run default has none: a lead alone.
# layout = vertical | horizontal | lead-solo | lead-pair. watchdog = true nudges stale/idle agents.
# The lead can work alone or spawn workers (see docs/reference/delegation.md).
# A second read or second opinion comes from a seat the lead spawns on another provider
# (spawn reviewer --using <review-profile>) and retires after its verdict. Builders are
# spawned the same way per slice and retired when the work is verified: no standing seat
# idles, and judgment stays separate from review on every slice.
# A colead is optional. To add one, bind it in [roster] (colead = <profile>) and set
# workers = colead and layout = lead-pair here; `ae init --colead <profile>` writes that
# shape. Under lead-pair the FIRST worker (worker.0) is the COLEAD seat — an EQUAL
# leadership peer of the lead (same level, sharing the leads window); main stays the
# technical lifecycle anchor (reboot handover), which is infrastructure, not seniority.
main = lead
layout = lead-solo
watchdog = true
# Installed ae checks for newer releases during validated ordinary use. This
# machine policy is global-only; a project's .ae/config cannot override it.
# auto_upgrade = on
# The order your sessions are drawn in on the fleet strip. The ones you name come
# first, in this order; the rest follow in creation order. Global-only, and picked
# up by a running session's watchdog within one cycle.
# fleet_order = aedev, thinking, infra
# Bare ae outside tmux first resumes the sessions a crashed tmux server held.
# Global-only, exact lowercase: on (the default) or off.
# restore = on
# on: every seat start asks its harness `<bin> --version` once (3 s at most) and records the
# answer, so `ae list` and `ae doctor` show which release each seat runs beside the newest one
# ae has captured fixtures for. A slow or interactive wrapper, or a start that must never run a
# second process, wants off. Global-only; exact lowercase `on` asks, absence or anything else
# does not (a new install writes it on).
version_probe = on
# The session's LOOK, applied at launch and refreshed by the watchdog. Both are
# session-scoped: a non-ae session on the same tmux server keeps your own theme.
# palette = darcula (the default) | a (neutral dark) | b (warmer neutrals).
# icons = off draws the ASCII fallback (x ! * & ~ + ? -) rather than ✖ ⚠ ● ◉ ◔ ✓ ◌ ·.
# theme = off leaves your own status line, pane borders and menu styles alone;
#         ae still publishes every @ae_* value, so your format can read them.
# motion = off holds the working mark still at its accent colour.
# palette = darcula
# icons = on
# theme = on
# motion = on
# A new or resumed session opens the human chat as its first window and attaching
# lands there; chat = off keeps the seats' windows first, and chat = app runs ae app
# in that window instead. The orchestrator's own session never gets one.
# chat = on

# [features]
# Only lean is on by default. `ae features` lists every name and
# `ae features <name> on` sets it here. Global-only, exact lowercase on or off.
# compose = on

[prompt]
# ae already injects the full workspace protocol into every agent — the roster, the helper
# commands (send/ask/spawn/…), the delegation and comms rules — see the generated
# ~/.ae/sessions/<name>/workspace.md. Anything set here is APPENDED on top of that; per-project
# .ae/config overrides the global one. Uncomment to add your own house rules:
# instructions = "Always write tests. Prefer TypeScript."
# A long value goes in a block instead: the opener line is exactly instructions = """ and a
# line that is exactly """ closes it. Between them every line is raw text (# is not a comment,
# and a key = value line is not a key). A raw line that is exactly """ cannot appear inside
# the block — it would close it, and no escape exists.
# instructions = """
# SPEND POLICY: keep replies short.
# Cite the file for every claim.
# """
"##,
);

/// The text `ae compact` prints when it needs a name it cannot default.
pub const COMPACT_USAGE: &str =
    "Usage: ae compact [name]\n(Run inside an ae tmux session to compact it without naming it.)\n";

/// The text `ae help` prints — the glue's `cmd_help`, verbatim, except the
/// `ae compact` row, which carries the R5 definition (pinned below against
/// the const, since `concat!` takes literals only).
pub const HELP: &str = r"ae - agentic engineering: tmux multi-agent workspace

Usage:
  ae                     Restore crashed sessions, then open the app on every recorded
                         session (running or stopped) when both ends are a terminal,
                         or create one from the cwd when none is recorded; else attach
                         to the ae tmux server (list from inside it)
  ae --no-attach         Restore, then print the attach command instead of attaching
  ae --tmux              The tmux view: restore and attach (list from inside it), never the app
  ae <name>              Start, resume or reattach a named session, then open the app on
                         it when both ends are a terminal. Outside tmux without a terminal
                         on stdin, print the attach command. Otherwise attach in tmux.
  ae <name> --tmux       Start or reattach a named session in the tmux view, never the app
  ae <name> --solo       lead only, no colead
  ae <name> --solo --expect-uuid <uuid> --owner-input <ask-id>
                         Orchestrator only: drop another running session's colead on the owner's stored words
  ae <name> --dir <path> Start or reattach using an explicit origin directory
  ae <name> --no-attach  Start or reattach without attaching; print attach command
  ae <name> --resume     Resume an existing session, never create one (a stopped session
                         named like an ae command, such as `sessions`, resumes only so)
  ae <name> use <name>   Start session with a specific agent as main
  ae <name> --seat <agent>=<profile>
                         Use a different profile for one launch seat (repeatable)
  ae <name> --lead <profile> --colead <profile>
                         Shortcuts for the named lead and colead seats
  ae --local <name>      Start session in current directory (default)
  ae --copy <name>       Start session with full copy (includes untracked files)
  ae --worktree <name>   Start session with git worktree (tracked files only)
  ae <new-name> --setup <name>  choose admitted seats for a new session
  ae <new-name> --from <archive-uuid>
                         Start a NEW session that explicitly continues an archived one
                         (the main agent is told to read that archive's digest first)
  ae list [--running|--all|--stopped|--needs-attn|--active] [--json]
                         List sessions (running by default). 'ae list --help' has the
                         full filter set and what --json carries
  ae list --ended        Read archived incarnations (including marked reboot archives)
  ae next [--attach]     Name the top session needing attention (--attach jumps to it)
  ae brief [name] [--all] [--since <dur>] [--seat <agent>]
                         Card one session or the fleet: goal, the latest note per memo
                         topic, each agent's declared state, and who is waiting on you.
                         --seat prints ONE seat's seed pack instead: what a successor
                         continuing it on another tool needs
  ae board [session…] [--since <ts>] [--json] [--follow] [--lines <n>] [--assistant]
                         The filtered cross-fleet record: genuine human turns from
                         every seat's harness transcript (Claude Code, Codex, Grok,
                         Muse, Antigravity and OpenCode)
                         --assistant adds the model's replies (text only; off by default)
                         --follow keeps printing new rows and coverage changes every
                         5 s until interrupted (the selection is fixed at start)
                         --lines clips each text body to its first <n> lines, with a
                         `… +k lines` marker for the dropped remainder (not with --json)
  ae chat [session] [--follow] [--all]
                         The human lane of one session: lead-pair pane turns, chat-bridge
                         asks and replies, say lines, and live decision cards. Read only;
                         --follow keeps printing what is new every 5 s, --all adds replies
  ae app [session] [--new]
                         The fleet in a sidebar beside one session's overview, agents and
                         chat, drawn in this terminal; typing reaches the selected
                         session's lead pair. Plain ae opens it; a hand-typed ae app
                         prints a one-line hint saying so. One app runs per state root:
                         a second ae app focuses it inside the same tmux server and
                         takes it over from anywhere else. --new starts another app
                         that holds no record
  ae fleet run --items FILE --using SEATS --out DIR [--jobs N] [--each]
               [--prompt FILE] [--timeout SECONDS]
                         Give --items one item per line. In --prompt FILE, write
                         {item} where the line belongs
  ae fleet status DIR    Show counts and unfinished items
  ae setups [--dir PATH] [--session NAME] [--json]
      Show the seats each setup could use here without starting them.
  ae profiles --for <role> [--class bounded|ordinary|reserved] [--session <name>]
                         [--burn] [--pair <role> [--strong] | --against <seat>]
                         List the profiles your [admission] policy admits for a role, in
                         your [roles] order, judged over the stored quota readings, and
                         why it excludes the others. Automatic spawn uses the same policy.
                         --pair adds the report of a second role and the pairs across two
                         labs; --strong lets your two strong lists pair across tiers.
                         --against reads one seat's pane and excludes its lab
  ae profiles picture [--for <role>]
                         Show every global profile with its model, effort, client, the
                         catalog's list price and limits, and your [profile_notes]; --for
                         puts a matching manual avoid first. Advice only, offline, writes nothing
  ae profiles refresh [models.dev]
                         Ask the sources [workspace] profile_sources names for their
                         measurements, 24 h after a 200 or a valid 304 and 6 h after a
                         failure at the earliest, for the picture to show
  ae features [name on|off]  List or switch global experiments
  ae quota [--json]      Show local cached quota windows for configured agent profiles;
                         --json prints the same rows as one JSON document
  ae quota clear <stem> [-y]
                         The human ends a vendor block (client-LABEL or provider-NAME)
                         after a confirmation; an agent seat is refused
  ae usage [name…] [--hourly] [--json]
                         Show API-equivalent list-price usage for live sessions
                         ae fleet run jobs are not counted here.
  ae worktree gc [--idle <days>] [--residue | --remove <token>]
                         List this repo's linked worktrees and which may go: clean,
                         merged, idle and owned by no session. A dry run by default.
                         --residue shows the largest ignored paths by byte count.
                         --remove with the listed token removes exactly that set
  ae orchestrator        Start or reattach the orchestrator seat (a session named
                         orchestrator; config: ~/.ae/orchestrator.config)
  ae orchestrator --popup --client <name>
                         Pick a session, then one of its agents, in a tmux menu and
                         hand this client to that agent's pane (needs tmux 3.4+).
                         Status button and prefix a bindings supply the client name
  ae doctor [--refresh [name|all]]
                         Check local environment and optionally refresh existing session helpers
  ae init [--yes]        Discover installed harnesses and propose or write a global config
                         --ask-first uses each tool's own safety rules.
  ae login-start on|off|status  Restore sessions at the next Mac login (off by default)
  ae rename [old] <new>  Rename a running session
  ae watchdog <start|stop|status> [name]
                         Toggle the stale-agent watchdog for a session
  ae telegram <start|stop|status>
                         Machine-global Telegram bridge (forwards events to a chat)
  ae teams <start|stop|status|resolve>
                         Teams bridge, one daemon per state root (off by default);
                         resolve settles one unresolved post while it is stopped
  ae stop [name]         Pause session, keep ae + agent conversation state for resume
                         (or 'ae stop all')
  ae compact [name]
                         Compact every fixed seat of a session in place: checkpoint
                         each seat's durable state, then paste its compaction command.
                         dispatched means attempted: the command was pasted and Enter was sent; it is never proof of submission
                         observed idle means the seat's own frame read idle twice after the dispatch; it is never proof of compaction
                         Exits 1 when any admitted seat was not observed idle; a run that
                         admits no seat says 'no seat admitted' and exits 0.
                         A seat running it is skipped as 'initiating seat': it cannot
                         answer its own checkpoint, so run it from a shell outside every seat.
  ae refresh <session> [agent] [--expect-uuid <uuid>]
                         Give one idle Claude or Codex seat whose instructions are
                         stale or not proved the current ones and keep its
                         conversation: resume it in place, let it save its state,
                         compact it. Without an agent it means the main seat. A seat
                         that is not provably idle is refused and keeps running.
                         Run it from a shell outside every seat. It takes up to 16 min
  ae reseat <session> <agent> --using <profile[@client]> [--fast|--no-fast] [--no-slim] [--stop-unknown]
  ae reseat <session> <agent> --fast|--no-fast|--no-slim [--stop-unknown]
  ae reseat <session> <agent> --conversation <id>[@<login>] [--using <profile[@client]>] [--stop-unknown]
                         Move ONE seat to another profile in place: same slot, pane, name
                         and records. Another account of the same tool keeps the whole
                         conversation; across tools the successor is handed ae's account
                         of the seat. Only a seat whose frame reads idle is stopped;
                         --stop-unknown also stops one whose frame ae cannot read, and a
                         codex seat the watchdog judged frozen (Busy, screen unchanged) on
                         two identical reads. That witness is a pane option: a forged one can
                         make this opted-in reseat stop a Busy seat whose two reads match,
                         and a running turn whose screen stays still can be stopped too
                         --no-slim restores the full worker context.
                         --fast / --no-fast run the seat at its client's Fast mode or
                         standard tier from its next start on (today codex only); without
                         --using the seat keeps its profile and account.
                         --conversation starts the seat on exactly that Claude
                         conversation or on nothing; ae does not check how it is
                         related to the one the seat leaves
  ae reboot [-f] [--keep-history] [--digest-only] [name]
                         Hand this session over to a fresh one: archive the memory, end
                         it, and start the roster your config names now against that
                         archive. --digest-only does the same without asking the main agent
                         for a handover first. For a preview that changes nothing:
                         ae archive preview [name]
  ae archive preview [name]
                         Print the digest an end would archive (read-only; writes nothing)
  ae end|rm [-f] [--purge-history|--keep-history] [name]
                         End session. With --copy or --worktree, commit new work and push
                         it to ae/<name>, unless a remote branch already holds it or there
                         is no origin. ARCHIVE its memory to
                         ~/.ae/archive/<session-uuid>/, then remove ae state and the
                         session's own copy or worktree. That directory stays unless ae
                         proves that a remote holds its commit and that nothing in it
                         would be lost. The archive
                         is mandatory: if it cannot be written, the end fails and nothing
                         is deleted. KEEPS the claude/codex/agy conversation files by default
                         (token history); --purge-history deletes them AND writes no
                         archive (removing any existing one) ([workspace]
                         purge_agent_history sets the default). (or 'ae end all')
                         --assume-stopped ends a named session whose tmux server does not answer:
                         only after a restart of this machine, or with no server record.
  ae upgrade             Install the latest tagged immutable release; takes no arguments.
                         It also moves every session it can place to the new version and
                         restarts the companion daemons; running agents stay running.
                         AE_VERSION=<calver> pins one release; unpinned, it exits
                         already-current when the latest is not newer
  ae licenses            Print the licenses and notices for this platform offline
  ae version             Show version, tmux floor, auto-upgrade policy and last check
  ae help                Show this help

Modes: --local (default), --copy (full cp -a), --worktree (git worktree).
Sessions persist across reboots. Agents with session support resume conversations; others start fresh.
When inside an ae session, stop and end work without specifying the name.

Config: ~/.ae/config (per-project override: .ae/config in project dir)
Session helpers, in every session dir: send, relay, ask, review, reply, withdraw, accept,
  requests, state, mark-done, goal, desk, memo, say, peek (peak), agents, quota, usage, focus,
  interrupt, spawn, retire, relaunch.
  ae @<session> <helper> [args...]
                         Run one of those helpers against a session, the short way
                         (e.g. ae @demo send lead 'ready'). Canonical session names
                         only; a session named before that grammar stays link-only.
                         The session dir's own link is always valid, and a bare helper
                         name is still refused. The typed session picks the session,
                         never who you are.
Run 'ae doctor' after install or agent CLI upgrades.
Run 'ae doctor --refresh' after updating ae to regenerate existing session helpers.
";

/// The text `ae list --help` prints — the glue's `LISTHELP` heredoc, verbatim.
pub const LIST_HELP: &str = r"Usage: ae list [--running | --all | --stopped | --needs-attn | --active] [--json]
  (default)    running sessions only
  --running    running sessions only (explicit)
  --all        running sessions, then stopped ones
  --stopped    stopped sessions only
  --needs-attn only running sessions that need you — declared
               waiting-user/blocked (a waiting-agent past its ceiling and a
               prompt only you may answer read as blocked) or watchdog-derived
               dead/limit/throttled; stale and unanswered asks do not count;
               implies running-only
               (aliases: --needs-me, --needs, --attn)
  --active     only running sessions with recent activity (an ae event in the
               last 5 min). Implies running-only (alias: --busy)
  --json       machine-readable digest (schema_version, per-session
               needs_attention + attention reason, per-agent state); honours
               the filters above.
  --ended      separate read-only archive index: UUID, name, archived-at, reason,
               work dir; cannot combine with live filters or --json.
";

/// `ae status` — CUT, and the arm is the refusal.
pub const RETIRED_STATUS: &str =
    "Error: 'ae status' was retired. Use 'ae list' (add --json for the full record).\n";

/// `ae hub` — not a command, and the arm is the refusal that says so.
pub const RETIRED_ORCHESTRATOR: &str = "Error: 'ae hub' was retired.\nThe orchestrator seat is 'ae orchestrator'; the fleet picker is 'ae orchestrator --popup'.\n";

/// `ae transfer` — CUT rather than ported, and the arm is the refusal.
pub const RETIRED_TRANSFER: &str = "Error: 'ae transfer' was cut, not ported — ae does no cross-machine session sync.\nMove the WORK instead: 'ae end <name> --keep-history' commits the work of a --worktree or --copy session, pushes it to the 'ae/<name>' branch\nunless a remote branch already holds it, and ends the session here. Check which remote branch holds the work,\nthen start a session from that branch on the other machine.\n";

/// `ae archive`'s usage, for a second word that is not `preview`.
pub const ARCHIVE_USAGE: &str = "Usage: ae archive preview [session-name]\n";

/// The refusal a nameless `ae archive preview` gets outside a session.
pub const ARCHIVE_PREVIEW_USAGE: &str = "Usage: ae archive preview [session-name]\n(Run inside an ae tmux session to preview it without naming it.)\n";

/// What `ae --tmux --no-attach` prints, in either order: the tmux view IS the
/// attach, so there is nothing left to detach from.
pub const TMUX_NO_ATTACH: &str =
    "ae: --tmux attaches the tmux view, so it cannot take --no-attach.\n";

/// The exit code a usage error takes — the crate's, kept distinct from `1`.
pub const EXIT_USAGE: u8 = 2;

/// The exit code an operation that could not be carried out takes.
pub const EXIT_FAILED: u8 = 1;

/// Every word [`route`] answers ITSELF that is also a legal session name.
///
/// A name in this set can never be reached by `ae <name>` again: the route
/// takes the word before any state is read. The set is refused at the two
/// places a session name is CREATED — an explicit launch and a rename — so
/// adding a verb closes the whole class rather than the one word that slice
/// happened to add. Sorted, and pinned against [`route`]'s own arms.
///
/// The flag spellings (`-h`, `--help`, `--version`, `-V`) are deliberately
/// absent: the name grammar refuses a leading `-` already.
pub const ROUTED_VERBS: &[&str] = &[
    "app",
    "archive",
    "board",
    "brief",
    "chat",
    "compact",
    "console",
    "doctor",
    "end",
    "features",
    "fleet",
    "help",
    "hub",
    "init",
    "jump",
    "licenses",
    "list",
    "login-start",
    "loop",
    "ls",
    "next",
    "orchestrator",
    "profiles",
    "quota",
    "reboot",
    "refresh",
    "rename",
    "reseat",
    "rm",
    "setups",
    "stats",
    "status",
    "stop",
    "teams",
    "telegram",
    "transfer",
    "upgrade",
    "usage",
    "version",
    "watchdog",
    "web",
    "worktree",
];

/// A final help word after positional arguments. An earlier option can
/// own the last word as its value, so leave those calls to their parser.
pub(crate) fn command_help(args: &[String]) -> Option<String> {
    let [verb, middle @ .., last] = args else {
        return None;
    };
    if !matches!(last.as_str(), "-h" | "--help")
        || !ROUTED_VERBS.contains(&verb.as_str())
        || middle.iter().any(|word| word.starts_with('-'))
    {
        return None;
    }
    let command = match verb.as_str() {
        "console" => "chat",
        "loop" => "watchdog",
        "features" | "help" | "version" | "list" | "ls" | "next" | "jump" | "orchestrator" => {
            return None;
        }
        "profiles"
            if matches!(
                middle.first().map(String::as_str),
                Some("picture" | "refresh")
            ) =>
        {
            return None;
        }
        "stats" => return Some(format!("{}\n", crate::taskstats::USAGE)),
        "web" => return Some(crate::web::Usage(None).to_string()),
        other => other,
    };
    let mut usage = String::new();
    let mut include = false;
    for line in HELP.lines() {
        if let Some(row) = line.strip_prefix("  ae ") {
            include = row
                .split_whitespace()
                .next()
                .is_some_and(|head| head.split('|').any(|alias| alias == command));
        } else if !line.starts_with("    ") {
            include = false;
        }
        if include {
            if usage.is_empty() {
                usage.push_str("Usage:\n");
            }
            usage.push_str(line);
            usage.push('\n');
        }
    }
    (!usage.is_empty()).then_some(usage)
}

/// Whether a session may never be NAMED `name` — the ONE owner of that
/// question, for the launch and the rename alike.
///
/// `orchestrator` is the single exemption, and it is not a hole: ae's own
/// canonical seat IS the session of that name, so the word reaches its session
/// instead of stealing it. Every other verb would leave a session nothing can
/// address.
#[must_use]
pub fn name_is_routed_verb(name: &str) -> bool {
    name != crate::orchestrator::ORCHESTRATOR_SESSION && ROUTED_VERBS.contains(&name)
}

/// What the launch and the rename print when they refuse such a name.
#[must_use]
pub fn routed_verb_refusal(name: &str) -> String {
    format!(
        "Error: '{name}' is an ae command, so `ae {name}` would never reach a session of that name. Pick another name."
    )
}

/// The fleet nouns a caller types meaning `ae list`.
const FLEET_NOUNS: &[&str] = &["agent", "agents", "seat", "seats", "session", "sessions"];

/// The command a mistyped session name most likely meant, when `name` is one of
/// the near-miss words: a [`ROUTED_VERBS`] entry plus `s`, or a [`FLEET_NOUNS`]
/// word. Exact and case-sensitive, like [`name_is_routed_verb`]; no edit
/// distance, which would trap short legitimate names.
fn near_miss_command(name: &str) -> Option<&str> {
    if FLEET_NOUNS.contains(&name) {
        return Some("list");
    }
    name.strip_suffix('s')
        .filter(|verb| ROUTED_VERBS.contains(verb))
}

/// What a launch CREATING a session, and a rename into a new name, print when
/// `name` is a near-miss word; `None` for every other name.
#[must_use]
pub fn near_miss_refusal(name: &str) -> Option<String> {
    let command = near_miss_command(name)?;
    Some(format!(
        "Error: '{name}' looks like a mistyped ae command, not a new session name. Did you mean: ae {command}? No session was created; pick another name to create one."
    ))
}

/// What a launch RESUMING a stopped session prints when `name` is a near-miss
/// word and nothing says the resume is meant; `None` for every other name. The
/// deliberate spelling is `ae <name> --resume`.
#[must_use]
pub fn near_miss_resume_refusal(name: &str) -> Option<String> {
    let command = near_miss_command(name)?;
    Some(format!(
        "Error: '{name}' looks like a mistyped ae command, and a stopped session of that name exists. Did you mean: ae {command}? Resume it with: ae {name} --resume"
    ))
}

/// The session a first use creates, named from `base`, the last component of
/// the canonical cwd: every character outside `[A-Za-z0-9_-]` becomes `-`, runs
/// of `-` collapse, leading characters are dropped until `[A-Za-z0-9]`, and the
/// rest is cut to 124 bytes; nothing left is `ae`. A word the entry answers
/// itself, a near-miss word and `orchestrator` take `-1`, so the name stays
/// addressable and always satisfies the session grammar.
#[must_use]
pub fn first_use_name(base: &str) -> String {
    let mut name = String::new();
    for ch in base.chars() {
        let ch = if ch.is_ascii_alphanumeric() || ch == '_' {
            ch
        } else {
            '-'
        };
        if ch != '-' || !name.ends_with('-') {
            name.push(ch);
        }
    }
    let mut name = name
        .trim_start_matches(|ch: char| !ch.is_ascii_alphanumeric())
        .to_owned();
    name.truncate(124);
    if name.is_empty() {
        name.push_str("ae");
    }
    if ROUTED_VERBS.contains(&name.as_str()) || near_miss_command(&name).is_some() {
        name.push_str("-1");
    }
    name
}

/// The ambient facts an invocation carries — every one of them resolved from a
/// door in [`crate::doors`], and none of them readable from the argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preamble {
    /// `AE_HOME` — where every piece of ae state lives.
    pub home: PathBuf,
    /// The caller's working directory.
    pub cwd: PathBuf,
    /// The global config file, when one was selected.
    pub global: Option<PathBuf>,
    /// The origin-local `.ae/config`, when there is one.
    pub local: Option<PathBuf>,
    /// `socket`, `name`, `ambiguous` or empty — the resolved server's kind.
    pub server_kind: String,
    /// The resolved server's value.
    pub server_value: String,
    /// The launch target before a running named server is upgraded to its
    /// socket spelling. Bare `ae` keeps this spelling in attach hints.
    pub launch_target: Option<ServerId>,
    /// The tmux server whose client invoked ae, resolved from `$TMUX` alone.
    pub caller_server: Option<ServerId>,
    /// Whether the caller is genuinely inside a tmux pane (attach vs switch).
    pub inside_tmux: bool,
    /// Whether to attach once the session is up.
    pub attach: bool,
    /// The operator's `AE_NO_AUTOSTART=1`: start no companion — neither the
    /// watchdog nor the Telegram bridge.
    pub no_autostart: bool,
    /// Who asked: [`crate::session_launch::Starter::Autostart`] is the
    /// orchestrator autostart's own seat launch (`--autostart`), which leaves a
    /// live seat alone. Never a typed command.
    pub starter: crate::session_launch::Starter,
}

impl Default for Preamble {
    /// `attach` is the only field whose zero value is wrong: a launch attaches
    /// unless it is told not to, which is what the glue's `ATTACH_ON_READY`
    /// meant.
    fn default() -> Self {
        Self {
            home: PathBuf::new(),
            cwd: PathBuf::new(),
            global: None,
            local: None,
            server_kind: String::new(),
            server_value: String::new(),
            launch_target: None,
            caller_server: None,
            inside_tmux: false,
            attach: true,
            no_autostart: false,
            starter: crate::session_launch::Starter::Caller,
        }
    }
}

impl Preamble {
    /// The launch's own preamble, rebuilt as `_launch`'s flags.
    #[must_use]
    pub fn launch_argv(&self, user: &[String]) -> Vec<String> {
        let mut argv = vec![crate::cli::LAUNCH.to_owned()];
        argv.push("--home".to_owned());
        argv.push(self.home.to_string_lossy().into_owned());
        argv.push("--cwd".to_owned());
        argv.push(self.cwd.to_string_lossy().into_owned());
        if let Some(global) = &self.global {
            argv.push("--global".to_owned());
            argv.push(global.to_string_lossy().into_owned());
        }
        if let Some(local) = &self.local {
            argv.push("--local-config".to_owned());
            argv.push(local.to_string_lossy().into_owned());
        }
        if self.no_autostart {
            argv.push("--no-autostart".to_owned());
        }
        if self.starter == crate::session_launch::Starter::Autostart {
            argv.push(crate::orchestrator::AUTOSTART_FLAG.to_owned());
        }
        argv.extend(self.server_argv());
        if let Some(ServerId::Selected(Selector::Socket(socket))) = &self.caller_server {
            argv.push("--caller-socket".to_owned());
            argv.push(socket.to_string_lossy().into_owned());
        }
        argv.push(
            if self.attach {
                "--attach"
            } else {
                "--no-attach"
            }
            .to_owned(),
        );
        if self.inside_tmux {
            argv.push("--inside-tmux".to_owned());
        }
        argv.push("--".to_owned());
        argv.extend_from_slice(user);
        argv
    }

    /// The typed server pair, or nothing when neither half resolved.
    fn server_argv(&self) -> Vec<String> {
        if self.server_kind.is_empty() && self.server_value.is_empty() {
            return Vec::new();
        }
        vec![
            "--server-kind".to_owned(),
            self.server_kind.clone(),
            "--server".to_owned(),
            self.server_value.clone(),
        ]
    }

    /// The sessions root under this home.
    #[must_use]
    pub fn sessions(&self) -> PathBuf {
        self.home.join("sessions")
    }
}

/// What a human-typed invocation resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `ae help` — [`HELP`] on stdout, exit 0.
    Help,
    /// `ae version` — the version line on stdout, exit 0.
    Version,
    /// `ae list --help` — [`LIST_HELP`] on stderr, exit 0.
    ListHelp,
    /// One of the four cut words: the text on stderr, exit 2.
    Retired(&'static str),
    /// `ae archive preview [name]` — the name still has to be resolved and
    /// path-checked against the live world, which is the caller's job.
    ArchivePreview(Option<String>),
    /// `ae archive <anything else>` — [`ARCHIVE_USAGE`], exit 1.
    ArchiveUsage,
    /// A word the core already answers: the effective argv, environmental facts
    /// appended, for the ordinary dispatch.
    Core(Vec<String>),
    /// `ae compact …`: the R9 tripwire is answered before the preamble, and
    /// a bare tail reaches the stateful verb through this route.
    Compact(Vec<String>),
    /// An EMPTY argv: open the app on a terminal, else attach to the ae tmux
    /// server or list from inside it.
    Attach,
    /// Exactly `ae --no-attach`: the bare form, minus the attach.
    BareDetached,
    /// Exactly `ae --tmux`: the bare form with the tmux view, never the app.
    BareTmux,
    /// `ae --tmux --no-attach`, in either order: [`TMUX_NO_ATTACH`], exit 2.
    TmuxNoAttach,
    /// Everything else: create or resume an explicitly named session.
    Launch(Vec<String>),
}

/// Which route the user's argv takes — the glue's `case` statement, whole.
///
/// A `_`-prefixed first word never arrives: [`crate::run`] dispatches the core's
/// own namespace before this is called.
///
/// `pane` is `$TMUX_PANE`, which only two words need: `stop` and `watchdog`
/// both answer "is the target the session I am in", and that question starts
/// from the pane this process sits in. An explicit `--pane` in the caller's own
/// argv WINS, because in a `run-shell` child the inherited variable names a
/// FOREIGN pane and the expanded `#{pane_id}` is the only trustworthy answer.
///
/// ```
/// use ae::entry::{Preamble, Route, route};
/// let preamble = Preamble::default();
/// assert_eq!(route(&preamble, &[], None), Route::Attach);
/// assert!(matches!(route(&preamble, &["status".to_owned()], None), Route::Retired(_)));
/// ```
#[must_use]
pub fn route(preamble: &Preamble, argv: &[String], pane: Option<&str>) -> Route {
    let tail = || argv[1..].to_vec();
    match argv.first().map(String::as_str) {
        None => Route::Attach,
        Some("--no-attach") if argv.len() == 1 => Route::BareDetached,
        Some("--tmux") if argv.len() == 1 => Route::BareTmux,
        Some("--tmux" | "--no-attach") if is_tmux_no_attach(argv) => Route::TmuxNoAttach,
        Some("list" | "ls") => {
            if argv[1..]
                .iter()
                .any(|word| word == "-h" || word == "--help")
            {
                Route::ListHelp
            } else {
                Route::Core(with_head("list", &tail()))
            }
        }
        Some("next" | "jump") => Route::Core(with_head("next", &tail())),
        Some("brief") => Route::Core(with_head("brief", &tail())),
        Some("board") => Route::Core(with_head("board", &tail())),
        // Keep the deprecated console alias routed so it cannot launch a
        // session named after the old command.
        Some("chat" | "console") => Route::Core(with_head("chat", &tail())),
        Some("app") => Route::Core(with_head("app", &tail())),
        Some("web") => Route::Core(with_head("web", &tail())),
        Some("features") => Route::Core(with_head("features", &tail())),
        Some("fleet") => Route::Core(with_head("fleet", &tail())),
        Some("profiles") => Route::Core(with_head("profiles", &tail())),
        Some("quota") => Route::Core(with_head("quota", &tail())),
        Some("usage") => Route::Core(with_head("usage", &tail())),
        Some("setups") => Route::Core(with_head("setups", &tail())),
        Some("stats") => Route::Core(with_head("stats", &tail())),
        Some("worktree") => Route::Core(with_head("worktree", &tail())),
        Some("reboot") => Route::Core(with_head(crate::cli::COMPACT, &tail())),
        Some("compact") => Route::Compact(tail()),
        Some("archive") => match argv.get(1).map(String::as_str) {
            Some("preview") => Route::ArchivePreview(argv.get(2).cloned()),
            _ => Route::ArchiveUsage,
        },
        Some("doctor") => Route::Core(with_head(crate::cli::DOCTOR, &tail())),
        Some("init") => Route::Core(with_head(crate::cli::INIT, &tail())),
        Some("login-start") => Route::Core(argv.to_vec()),
        Some("stop") => Route::Core(with_head(
            crate::cli::STOP,
            &with_pane(&tail(), pane, &["--reason"]),
        )),
        Some("rename") => Route::Core(with_head(crate::cli::RENAME, &tail())),
        Some("refresh") => Route::Core(with_head(crate::cli::REFRESH, &tail())),
        Some("reseat") => Route::Core(with_head(crate::cli::RESEAT, &tail())),
        // `loop` is the deprecated spelling of the renamed feature, kept as an
        // alias for sessions created before it.
        Some("watchdog" | "loop") => Route::Core(with_head(
            crate::cli::WATCHDOG,
            &with_pane(&tail(), pane, &[]),
        )),
        Some("telegram") => Route::Core(with_head(
            crate::cli::TELEGRAM,
            &telegram_tail(preamble, &tail()),
        )),
        Some("teams") => Route::Core(with_head(crate::cli::TEAMS, &teams_tail(preamble, &tail()))),
        Some("end") => Route::Core(with_head(crate::cli::END, &tail())),
        // The same end; the marker keeps the word the user typed for refusals.
        Some("rm") => {
            let mut words = vec![crate::lifecycle::end::RM_MARKER.to_owned()];
            words.extend(tail());
            Route::Core(with_head(crate::cli::END, &words))
        }
        Some("status") => Route::Retired(RETIRED_STATUS),
        // The BARE word is a launch of the orchestrator seat, which needs the
        // preamble like any launch; with a tail (`--popup`) it is the core's picker.
        Some("orchestrator") => {
            let tail = tail();
            if crate::orchestrator::launch_tail_is_valid(&tail) {
                let mut launch = crate::orchestrator::seat_launch_args();
                launch.extend(tail);
                Route::Launch(launch)
            } else {
                Route::Core(with_head("orchestrator", &tail))
            }
        }
        Some("hub") => Route::Retired(RETIRED_ORCHESTRATOR),
        Some("transfer") => Route::Retired(RETIRED_TRANSFER),
        Some("help" | "-h" | "--help") => Route::Help,
        Some("version" | "--version" | "-V") => Route::Version,
        // `crate::run` answers `upgrade` and `licenses` above the install gate, so the binary
        // never reaches these arms; they keep this match the whole map of the
        // words ae answers itself, which is the set no session may be named.
        Some("upgrade") => Route::Core(with_head("upgrade", &tail())),
        Some("licenses") => Route::Core(with_head("licenses", &tail())),
        Some(_) => Route::Launch(argv.to_vec()),
    }
}

/// Whether `argv` is exactly `--tmux` and `--no-attach`, in either order.
fn is_tmux_no_attach(argv: &[String]) -> bool {
    matches!(argv, [first, second]
        if (first == "--tmux" && second == "--no-attach")
            || (first == "--no-attach" && second == "--tmux"))
}

/// `head` followed by `tail` — the one shape every translated word takes.
fn with_head(head: &str, tail: &[String]) -> Vec<String> {
    let mut argv = Vec::with_capacity(tail.len() + 1);
    argv.push(head.to_owned());
    argv.extend_from_slice(tail);
    argv
}

/// Append `--pane <id>` unless the caller named one itself. The operand of a
/// word in `valued` is its value, whatever it spells: the core consumes it
/// before it reads any other flag, so `--reason --pane` is a reason, not a
/// pane.
fn with_pane(tail: &[String], pane: Option<&str>, valued: &[&str]) -> Vec<String> {
    let mut named = false;
    let mut words = tail.iter();
    while let Some(word) = words.next() {
        if valued.contains(&word.as_str()) {
            // A valued word with no operand is the core's refusal to make
            // ("--reason requires a text"): nothing is injected behind it, or
            // the injected `--pane` would become its operand.
            if words.next().is_none() {
                return tail.to_vec();
            }
        } else if word == "--pane" || word.starts_with("--pane=") {
            named = true;
        }
    }
    let mut words = tail.to_vec();
    if let Some(pane) = pane.filter(|id| !id.is_empty() && !named) {
        words.push("--pane".to_owned());
        words.push(pane.to_owned());
    }
    words
}

/// Supply only missing defaults. The core takes the last value of each flag,
/// and must see a lone typed server half as an incomplete pair. Expand a
/// token path under the same user home that bridge autostart derives.
fn telegram_tail(preamble: &Preamble, tail: &[String]) -> Vec<String> {
    let mut words = tail.to_vec();
    if let Some(global) = &preamble.global
        && !typed_flag(tail, &["--config"])
    {
        words.push("--config".to_owned());
        words.push(global.to_string_lossy().into_owned());
    }
    if !typed_flag(tail, &["--home"]) {
        let home =
            crate::instance::user_home(&preamble.home).unwrap_or_else(|| preamble.home.clone());
        words.push("--home".to_owned());
        words.push(home.to_string_lossy().into_owned());
    }
    if !typed_flag(tail, &["--server", "--server-kind"]) {
        words.extend(preamble.server_argv());
    }
    words
}

/// `ae teams`'s argv: the selected config as `--preamble-config`, so the
/// lifecycle tells it from a `--config` the human typed (only a typed flag
/// moves a recorded bridge source); the resolved server only when the human
/// typed neither server flag, so a lone typed half is still
/// refused as an incomplete pair; and no `--home`: the bridge expands `~`
/// against the user's own home, which the lifecycle derives from the state
/// root.
fn teams_tail(preamble: &Preamble, tail: &[String]) -> Vec<String> {
    let mut words = Vec::new();
    if let Some(global) = &preamble.global {
        words.push("--preamble-config".to_owned());
        words.push(global.to_string_lossy().into_owned());
    }
    if !typed_flag(tail, &["--server", "--server-kind"]) {
        words.extend(preamble.server_argv());
    }
    words.extend_from_slice(tail);
    words
}

/// Look only in flag positions, skipping each lifecycle flag's value.
fn typed_flag(tail: &[String], wanted: &[&str]) -> bool {
    let mut rest = tail;
    while let [word, after @ ..] = rest {
        if wanted.contains(&word.as_str()) {
            return true;
        }
        match word.as_str() {
            "--config" | "--home" | "--server" | "--server-kind" => {
                rest = after.get(1..).unwrap_or_default();
            }
            _ => rest = after,
        }
    }
    false
}

/// Whether `name` could be a DIRECT CHILD of the sessions root, by pure string
/// structure — the belt to the grammar, before anything on disk is touched.
#[must_use]
pub fn is_direct_child_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && name != "." && name != ".."
}

#[cfg(test)]
#[path = "entry_seeds_spec.rs"]
mod entry_seeds_spec;

#[cfg(test)]
mod tests {

    #[test]
    fn every_refused_name_is_a_word_the_route_answers_itself() {
        let seat = crate::orchestrator::ORCHESTRATOR_SESSION;
        for verb in ROUTED_VERBS.iter().filter(|verb| **verb != seat) {
            assert!(
                !matches!(route(&preamble(), &argv(&[verb]), None), Route::Launch(_)),
                "a name is refused for '{verb}' only because the route takes that word"
            );
            assert!(
                crate::session_launch::name::is_session_name(verb),
                "'{verb}' could never be a session name anyway, so it does not belong here"
            );
        }
        // The seat's own word is the exception that proves the rule: it takes
        // the Launch route, because the session it launches IS ae's own seat.
        assert!(matches!(
            route(&preamble(), &argv(&[seat]), None),
            Route::Launch(_)
        ));
        let mut sorted = ROUTED_VERBS.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, ROUTED_VERBS.to_vec(), "the set is sorted");
    }

    #[test]
    fn the_canonical_orchestrator_is_the_one_routed_word_a_session_may_be_named() {
        let seat = crate::orchestrator::ORCHESTRATOR_SESSION;
        assert!(ROUTED_VERBS.contains(&"chat"), "chat is a command");
        assert!(ROUTED_VERBS.contains(&seat), "the route answers it");
        // ...and yet a session IS named that: `ae orchestrator` reaches its own
        // seat rather than stealing the word.
        assert!(!name_is_routed_verb(seat));
        for verb in ROUTED_VERBS.iter().filter(|verb| **verb != seat) {
            assert!(name_is_routed_verb(verb), "{verb}");
        }
        for name in ["my-feature", "", "listing", "List", "reseated"] {
            assert!(!name_is_routed_verb(name), "{name}");
        }
    }

    /// The near-miss set, spelled from the rulings and never from the code:
    /// every routed verb plus `s` answers `ae <verb>`, and the six fleet nouns
    /// answer `ae list`.
    fn expected_near_misses() -> Vec<(String, String)> {
        let mut set: Vec<(String, String)> = ROUTED_VERBS
            .iter()
            .map(|verb| (format!("{verb}s"), (*verb).to_owned()))
            .collect();
        for noun in ["agent", "agents", "seat", "seats", "session", "sessions"] {
            set.push((noun.to_owned(), "list".to_owned()));
        }
        set
    }

    #[test]
    fn the_near_miss_set_is_every_routed_verb_plus_s_and_the_six_fleet_nouns() {
        let expected = expected_near_misses();
        for (word, command) in &expected {
            assert_eq!(
                near_miss_refusal(word),
                Some(format!(
                    "Error: '{word}' looks like a mistyped ae command, not a new session name. Did you mean: ae {command}? No session was created; pick another name to create one."
                )),
                "{word}"
            );
        }
        // Nothing else: the members' own neighbours are members only when the
        // rulings name them, and the legitimate near names stay free.
        let mut probes: Vec<String> = ["sessionx", "my-sessions", "listing", "", "Sessions", "s"]
            .map(str::to_owned)
            .to_vec();
        for word in expected
            .iter()
            .map(|(word, _)| word.as_str())
            .chain(ROUTED_VERBS.iter().copied())
        {
            probes.push(word.to_owned());
            probes.push(format!("{word}x"));
            probes.push(format!("x{word}"));
            probes.push(format!("{word}s"));
            probes.push(format!("{word}es"));
            probes.push(word.to_uppercase());
            probes.push(word[1..].to_owned());
            probes.push(word[..word.len() - 1].to_owned());
        }
        for probe in probes {
            assert_eq!(
                near_miss_refusal(&probe).is_some(),
                expected.iter().any(|(word, _)| *word == probe),
                "'{probe}'"
            );
        }
    }

    #[test]
    fn the_resume_refusal_is_asked_of_the_same_near_miss_set_and_names_the_intent() {
        let expected = expected_near_misses();
        for (word, command) in &expected {
            assert_eq!(
                near_miss_resume_refusal(word),
                Some(format!(
                    "Error: '{word}' looks like a mistyped ae command, and a stopped session of that name exists. Did you mean: ae {command}? Resume it with: ae {word} --resume"
                )),
                "{word}"
            );
        }
        // Every other name, the orchestrator and the routed verbs included, is
        // never refused: only a near-miss word is.
        for word in ["sessionx", "my-sessions", "listing", "", "Sessions", "s"]
            .into_iter()
            .chain(ROUTED_VERBS.iter().copied())
        {
            assert!(near_miss_resume_refusal(word).is_none(), "'{word}'");
        }
    }

    #[test]
    fn the_near_miss_set_leaves_the_orchestrator_and_the_routed_verbs_alone() {
        // `orchestrator` is the one routed word a session may be named, and the
        // routed verbs themselves are `name_is_routed_verb`'s, not this set's.
        assert!(near_miss_refusal(crate::orchestrator::ORCHESTRATOR_SESSION).is_none());
        for verb in ROUTED_VERBS {
            assert!(near_miss_refusal(verb).is_none(), "{verb}");
        }
    }

    #[test]
    fn the_refusal_names_the_word_and_what_it_costs() {
        let text = routed_verb_refusal("brief");
        assert!(
            text.starts_with("Error: 'brief' is an ae command"),
            "{text}"
        );
        assert!(
            text.contains("`ae brief` would never reach a session"),
            "{text}"
        );
    }
    use super::{
        DEFAULT_CONFIG, HELP, LIST_HELP, Preamble, ROUTED_VERBS, Route, TMUX_NO_ATTACH,
        is_direct_child_name, name_is_routed_verb, near_miss_refusal, near_miss_resume_refusal,
        route, routed_verb_refusal,
    };

    /// A first-use name is the sanitised basename and always a legal session
    /// name; a word the entry answers takes `-1`.
    #[test]
    fn a_first_use_name_is_the_sanitised_basename_and_always_a_legal_session_name() {
        use super::first_use_name;
        for (base, want) in [
            ("My Project.v2", "My-Project-v2"),
            ("my-app", "my-app"),
            ("a  b", "a-b"),
            ("a__b", "a__b"),
            ("proj--x", "proj-x"),
            ("a-_-b", "a-_-b"),
            ("_hidden", "hidden"),
            (".config", "config"),
            ("-x", "x"),
            ("__init__", "init__"),
            ("héllo", "h-llo"),
            ("7zip", "7zip"),
            ("", "ae"),
            ("...", "ae"),
            ("日本語", "ae"),
        ] {
            assert_eq!(first_use_name(base), want, "{base:?}");
        }
        assert_eq!(first_use_name(&"a".repeat(200)), "a".repeat(124));
        assert_eq!(first_use_name(&"ab".repeat(70)), "ab".repeat(62));
        for verb in ROUTED_VERBS {
            assert_eq!(first_use_name(verb), format!("{verb}-1"), "{verb}");
        }
        for word in ["lists", "sessions", "agents", "seat", "boards"] {
            assert_eq!(first_use_name(word), format!("{word}-1"), "{word}");
        }
        assert_eq!(first_use_name("Lists"), "Lists", "exact and case-sensitive");
        for byte in 0u8..128 {
            let ch = char::from(byte);
            let name = first_use_name(&format!("{ch}{ch}x{ch}"));
            assert!(
                crate::session_launch::name::is_session_name(&name),
                "{byte}: {name:?}"
            );
        }
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn preamble() -> Preamble {
        Preamble {
            home: "/h".into(),
            cwd: "/c".into(),
            global: Some("/h/config".into()),
            ..Preamble::default()
        }
    }

    #[test]
    fn an_empty_argv_takes_the_attach_route() {
        assert_eq!(route(&preamble(), &[], None), Route::Attach);
    }

    #[test]
    fn the_cut_words_refuse_instead_of_becoming_session_names() {
        for word in ["status", "hub", "transfer"] {
            let Route::Retired(text) = route(&preamble(), &argv(&[word]), None) else {
                panic!("'{word}' must refuse, not launch");
            };
            assert!(text.starts_with("Error: "), "{text}");
        }
    }

    #[test]
    fn init_is_a_core_command_not_a_session_name() {
        assert_eq!(
            route(&preamble(), &argv(&["init", "--yes"]), None),
            Route::Core(argv(&["init", "--yes"]))
        );
    }

    #[test]
    fn quota_is_carried_as_the_public_command_the_early_dispatch_answers() {
        assert_eq!(
            route(&preamble(), &argv(&["quota"]), None),
            Route::Core(argv(&["quota"]))
        );
        assert_eq!(
            route(&preamble(), &argv(&["quota", "extra"]), None),
            Route::Core(argv(&["quota", "extra"]))
        );
    }

    #[test]
    fn usage_is_carried_as_the_public_command_the_early_dispatch_answers() {
        assert_eq!(
            route(&preamble(), &argv(&["usage", "demo", "--json"]), None),
            Route::Core(argv(&["usage", "demo", "--json"]))
        );
    }

    #[test]
    fn the_orchestrator_word_reaches_the_core_and_hub_refuses() {
        assert_eq!(
            route(&preamble(), &argv(&["orchestrator", "--popup"]), None),
            Route::Core(argv(&["orchestrator", "--popup"]))
        );
        assert_eq!(
            route(&preamble(), &argv(&["orchestrator"]), None),
            Route::Launch(argv(&["orchestrator"]))
        );
        for flag in ["--attach", "--no-attach", "--inside-tmux", "--no-autostart"] {
            assert_eq!(
                route(&preamble(), &argv(&["orchestrator", flag]), None),
                Route::Launch(argv(&["orchestrator", flag]))
            );
        }
        for flag in ["--popup", "--copy", "--worktree", "--from", "use", "--nope"] {
            assert!(
                matches!(
                    route(&preamble(), &argv(&["orchestrator", flag]), None),
                    Route::Core(_)
                ),
                "{flag} must remain a core usage error"
            );
        }
    }

    #[test]
    fn exactly_bare_no_attach_is_the_detached_bare_form() {
        assert_eq!(
            route(&preamble(), &argv(&["--no-attach"]), None),
            Route::BareDetached
        );
        for more in [["--no-attach", "demo"], ["demo", "--no-attach"]] {
            assert_eq!(
                route(&preamble(), &argv(&more), None),
                Route::Launch(argv(&more))
            );
        }
    }

    #[test]
    fn exactly_bare_tmux_is_the_tmux_view_and_refuses_no_attach() {
        assert_eq!(
            route(&preamble(), &argv(&["--tmux"]), None),
            Route::BareTmux
        );
        for pair in [["--tmux", "--no-attach"], ["--no-attach", "--tmux"]] {
            assert_eq!(route(&preamble(), &argv(&pair), None), Route::TmuxNoAttach);
        }
        for more in [["--tmux", "demo"], ["demo", "--tmux"]] {
            assert_eq!(
                route(&preamble(), &argv(&more), None),
                Route::Launch(argv(&more))
            );
        }
        assert!(TMUX_NO_ATTACH.contains("--tmux") && TMUX_NO_ATTACH.contains("--no-attach"));
    }

    #[test]
    fn upgrade_is_a_word_the_route_answers_so_no_session_takes_it() {
        assert_eq!(
            route(&preamble(), &argv(&["upgrade", "--check"]), None),
            Route::Core(argv(&["upgrade", "--check"]))
        );
        assert!(name_is_routed_verb("upgrade"));
    }

    #[test]
    fn an_underscore_word_never_reaches_the_router() {
        // The core's own namespace is dispatched before `route` is called, so
        // an internal word arriving here would be a caller bug.
        assert_eq!(
            route(&preamble(), &argv(&["_spawn", "/s/x", "helper"]), None),
            Route::Launch(argv(&["_spawn", "/s/x", "helper"]))
        );
    }

    #[test]
    fn the_human_words_translate_to_the_core_entries() {
        let table = [
            (argv(&["end", "-f", "x"]), argv(&["_end", "-f", "x"])),
            (argv(&["rm", "x"]), argv(&["_end", "--verb=rm", "x"])),
            (argv(&["reboot", "x"]), argv(&["_compact", "x"])),
            (argv(&["rename", "a", "b"]), argv(&["rename", "a", "b"])),
            (argv(&["ls", "--all"]), argv(&["list", "--all"])),
            (argv(&["jump", "--attach"]), argv(&["next", "--attach"])),
            (argv(&["brief", "--all"]), argv(&["brief", "--all"])),
        ];
        for (typed, effective) in table {
            assert_eq!(route(&preamble(), &typed, None), Route::Core(effective));
        }
    }

    #[test]
    fn compact_routes_to_the_tripwire_entry_not_the_core() {
        assert_eq!(
            route(&preamble(), &argv(&["compact", "--force", "x"]), None),
            Route::Compact(argv(&["--force", "x"]))
        );
        assert_eq!(
            route(&preamble(), &argv(&["compact"]), None),
            Route::Compact(vec![])
        );
    }

    #[test]
    fn list_help_is_routed_out_of_the_core_flag_parser() {
        assert_eq!(
            route(&preamble(), &argv(&["list", "--help"]), None),
            Route::ListHelp
        );
        assert_eq!(
            route(&preamble(), &argv(&["ls", "-h"]), None),
            Route::ListHelp
        );
        // Any other tail stays the core's to parse, unknown flags included.
        assert_eq!(
            route(&preamble(), &argv(&["list", "--nope"]), None),
            Route::Core(argv(&["list", "--nope"]))
        );
    }

    #[test]
    fn the_pane_is_appended_only_when_the_caller_named_none() {
        assert_eq!(
            route(&preamble(), &argv(&["stop", "x"]), Some("%7")),
            Route::Core(argv(&["_stop", "x", "--pane", "%7"]))
        );
        assert_eq!(
            route(&preamble(), &argv(&["stop", "x", "--pane=%3"]), Some("%7")),
            Route::Core(argv(&["_stop", "x", "--pane=%3"]))
        );
        assert_eq!(
            route(&preamble(), &argv(&["watchdog", "status"]), None),
            Route::Core(argv(&["_watchdog", "status"]))
        );
        // An empty variable is no pane at all.
        assert_eq!(
            route(&preamble(), &argv(&["stop"]), Some("")),
            Route::Core(argv(&["_stop"]))
        );
    }

    // `--reason` takes the next word as its text, so a reason that spells
    // `--pane` names no pane: the caller's own pane is still appended, and
    // `--self` keeps its caller. A real `--pane` beside a reason still wins.
    #[test]
    fn a_reason_that_spells_the_pane_flag_does_not_name_a_pane() {
        assert_eq!(
            route(
                &preamble(),
                &argv(&["stop", "--self", "--reason", "--pane"]),
                Some("%7")
            ),
            Route::Core(argv(&[
                "_stop", "--self", "--reason", "--pane", "--pane", "%7"
            ]))
        );
        assert_eq!(
            route(
                &preamble(),
                &argv(&["stop", "x", "--reason", "--pane=%3"]),
                Some("%7")
            ),
            Route::Core(argv(&[
                "_stop",
                "x",
                "--reason",
                "--pane=%3",
                "--pane",
                "%7"
            ]))
        );
        assert_eq!(
            route(
                &preamble(),
                &argv(&["stop", "x", "--reason=a", "--pane", "%3"]),
                Some("%7")
            ),
            Route::Core(argv(&["_stop", "x", "--reason=a", "--pane", "%3"]))
        );
        // A bare final `--reason` has no text: the tail stays as typed, so the
        // core's own missing-text refusal runs and no `--pane` becomes its text.
        for tail in [
            &["stop", "x", "--reason"][..],
            &["stop", "--self", "--reason"][..],
        ] {
            let mut expect = vec!["_stop"];
            expect.extend(&tail[1..]);
            assert_eq!(
                route(&preamble(), &argv(tail), Some("%7")),
                Route::Core(argv(&expect)),
                "{tail:?}"
            );
        }
        assert_eq!(
            route(
                &preamble(),
                &argv(&["stop", "--reason", "why", "--pane=%3"]),
                Some("%7")
            ),
            Route::Core(argv(&["_stop", "--reason", "why", "--pane=%3"]))
        );
    }

    #[test]
    fn doctor_carries_no_interpreter_fact_any_more() {
        // ae ships no interpreter, so there is no version of one to relay and
        // doctor has no interpreter row to fill.
        assert_eq!(
            route(&preamble(), &argv(&["doctor", "--refresh"]), None),
            Route::Core(argv(&["doctor", "--refresh"]))
        );
        assert_eq!(
            route(&preamble(), &argv(&["doctor"]), None),
            Route::Core(argv(&["doctor"]))
        );
    }

    #[test]
    fn telegram_carries_the_config_home_and_server_the_core_will_not_read() {
        let mut named = preamble();
        named.server_kind = "name".to_owned();
        named.server_value = "ae-dev".to_owned();
        assert_eq!(
            route(&named, &argv(&["telegram", "start"]), None),
            Route::Core(argv(&[
                "_telegram",
                "start",
                "--config",
                "/h/config",
                "--home",
                "/",
                "--server-kind",
                "name",
                "--server",
                "ae-dev",
            ]))
        );
    }

    #[test]
    fn archive_takes_preview_and_refuses_everything_else() {
        assert_eq!(
            route(&preamble(), &argv(&["archive", "preview", "x"]), None),
            Route::ArchivePreview(Some("x".to_owned()))
        );
        assert_eq!(
            route(&preamble(), &argv(&["archive", "preview"]), None),
            Route::ArchivePreview(None)
        );
        assert_eq!(
            route(&preamble(), &argv(&["archive"]), None),
            Route::ArchiveUsage
        );
        assert_eq!(
            route(&preamble(), &argv(&["archive", "publish"]), None),
            Route::ArchiveUsage
        );
    }

    #[test]
    fn the_launch_argv_is_the_preamble_then_the_users_words_verbatim() {
        let mut pre = preamble();
        pre.local = Some("/c/.ae/config".into());
        pre.server_kind = "socket".to_owned();
        pre.server_value = "/tmp/s".to_owned();
        pre.caller_server = Some(crate::inventory::ServerId::Selected(
            crate::meta::Selector::Socket("/tmp/caller".into()),
        ));
        pre.inside_tmux = true;
        pre.no_autostart = true;
        assert_eq!(
            pre.launch_argv(&argv(&["--worktree", "feature"])),
            argv(&[
                "_launch",
                "--home",
                "/h",
                "--cwd",
                "/c",
                "--global",
                "/h/config",
                "--local-config",
                "/c/.ae/config",
                "--no-autostart",
                "--server-kind",
                "socket",
                "--server",
                "/tmp/s",
                "--caller-socket",
                "/tmp/caller",
                "--attach",
                "--inside-tmux",
                "--",
                "--worktree",
                "feature",
            ])
        );
    }

    #[test]
    fn the_launch_argv_names_no_core_flag() {
        // `current_exe()` is the answer under this shape, and a flag would only
        // be a second, staler one.
        assert!(!preamble().launch_argv(&[]).iter().any(|w| w == "--core"));
    }

    #[test]
    fn a_direct_child_name_has_no_separator_and_is_not_a_dot() {
        assert!(is_direct_child_name("ok"));
        assert!(!is_direct_child_name(""));
        assert!(!is_direct_child_name("a/b"));
        assert!(!is_direct_child_name(".."));
        assert!(!is_direct_child_name("."));
    }

    #[test]
    fn the_embedded_texts_are_the_ones_the_glue_printed() {
        assert!(HELP.starts_with("ae - agentic engineering: tmux multi-agent workspace\n"));
        assert!(HELP.contains("  ae reboot [-f] [--keep-history] [--digest-only] [name]\n"));
        assert!(HELP.contains("  ae compact [name]\n"));
        assert!(
            HELP.contains(crate::seatcompact::DISPATCH_DEFINITION),
            "the help carries the R5 definition"
        );
        assert!(
            HELP.contains(crate::seatcompact::OBSERVED_DEFINITION),
            "the help carries the observed-idle definition"
        );
        assert!(HELP.contains("Exits 1 when any admitted seat was not observed idle;"));
        assert!(HELP.contains(&format!(
            "says '{}' and exits 0.",
            crate::seatcompact::NO_SEAT_ADMITTED
        )));
        assert!(HELP.contains(&format!(
            "skipped as '{}': it cannot",
            crate::seatcompact::INITIATING_SEAT
        )));
        assert!(HELP.contains(
            "  ae init [--yes]        Discover installed harnesses and propose or write a global config\n"
        ));
        assert!(HELP.ends_with("regenerate existing session helpers.\n"));
        assert!(
            HELP.contains(&format!(
                "  {}\n",
                crate::reseat::RESEAT_USAGE.trim_start_matches("Usage: ")
            )),
            "the help lists reseat in the form the verb itself prints"
        );
        assert!(
            HELP.contains("  ae upgrade             Install the latest tagged immutable release;")
        );
        assert!(
            HELP.contains("AE_VERSION=<calver>"),
            "the help says how to pin an upgrade"
        );
        assert!(LIST_HELP.starts_with("Usage: ae list ["));
        assert!(LIST_HELP.contains("--needs-attn"));
        assert!(DEFAULT_CONFIG.starts_with("# ae config — auto-created on first run"));
        assert!(DEFAULT_CONFIG.contains("\n[clients]\n"));
        assert!(DEFAULT_CONFIG.contains("\n[profiles]\n"));
        assert!(DEFAULT_CONFIG.contains("\n[roster]\n"));
        assert!(DEFAULT_CONFIG.contains("\n[workspace]\n"));
        assert!(DEFAULT_CONFIG.contains("\n[prompt]\n"));
        assert!(DEFAULT_CONFIG.contains(
            "astra63h = \"codex --yolo -m gpt-6.3-astra -c model_reasoning_effort=high\"\n"
        ));
        assert!(DEFAULT_CONFIG.contains("lead = fable52h\n"));
        assert!(!DEFAULT_CONFIG.contains("\ncolead = "));
        assert!(DEFAULT_CONFIG.contains("orchestrator = sol62orch\n"));
        assert!(DEFAULT_CONFIG.contains("main = lead\n"));
        assert!(!DEFAULT_CONFIG.contains("\nworkers = "));
        assert!(DEFAULT_CONFIG.contains("layout = lead-solo\n"));
        assert!(DEFAULT_CONFIG.contains("model_reasoning_effort=xhigh"));
        assert!(DEFAULT_CONFIG.contains("Prefer TypeScript.\"\n"));
        assert!(DEFAULT_CONFIG.contains("# instructions = \"\"\"\n"));
        assert!(
            DEFAULT_CONFIG.ends_with("# \"\"\"\n"),
            "the seeded config ends on the block example's closer"
        );
    }

    /// `ae reboot --digest-only` archives, ends and relaunches the session, and so does every
    /// other form of `ae reboot`. Only `ae archive preview` changes nothing.
    ///
    /// Kills: a help that calls a reboot flag a preview, and one that names no real preview.
    #[test]
    fn the_reboot_help_calls_no_form_harmless_and_names_the_preview() {
        let words = |verb: &str| {
            let asked = [verb.to_owned(), "--help".to_owned()];
            let text = super::command_help(&asked).expect("the verb has a help");
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let reboot = words("reboot");
        for harmless in ["writes nothing", "would say", "dry run", "read-only"] {
            assert!(!reboot.contains(harmless), "`{harmless}` in: {reboot}");
        }
        assert!(
            reboot.contains("archive the memory, end it, and start the roster"),
            "{reboot}"
        );
        assert!(
            reboot.contains("--digest-only does the same without asking the main agent"),
            "{reboot}"
        );
        assert!(
            reboot.ends_with("For a preview that changes nothing: ae archive preview [name]"),
            "{reboot}"
        );
        assert!(words("archive").contains("ae archive preview [name]"));
    }

    /// #280: the seeded comments recommend no retired profile and grade none
    /// into tiers; the tiers belong to the spend policy. The profile lines
    /// themselves are shipped defaults and stay.
    #[test]
    fn seeded_comments_name_no_retired_profile_and_no_tier() {
        let comments: Vec<&str> = DEFAULT_CONFIG
            .lines()
            .filter(|line| line.starts_with('#'))
            .collect();
        assert!(!comments.is_empty());
        for comment in comments {
            for banned in [
                "opus5",
                "fable5",
                "gpt56sol",
                "gpt6astra",
                "gpt56luna",
                "grok46",
                "gpt56terra",
                "fablex",
                "opusx",
                "astrax",
                "solx",
                "gpt61solx",
                "gpt62solx",
                "STRONG DEV",
                "BRAINPOWER",
                "CHORES",
                "REVIEWER",
            ] {
                assert!(!comment.contains(banned), "`{banned}` in: {comment}");
            }
        }
    }

    /// The repo's `config.sample` is the seeded config, byte for byte: the
    /// first line of each promises the mirror, and this keeps it true.
    #[test]
    fn config_sample_is_the_seeded_config_byte_for_byte() {
        assert_eq!(
            include_str!("../../config.sample"),
            DEFAULT_CONFIG,
            "config.sample drifted from DEFAULT_CONFIG: copy the const into it"
        );
    }
}
