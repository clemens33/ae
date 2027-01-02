//! `ae doctor` — the environment report, plus the two internal entries beside
//! it: `_check-deps` (the launch prelude's hard-dependency gate) and
//! `_shims-render` (the session helper set, republished).

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::state::{EXIT_FAILED, EXIT_USAGE};

/// The usage line, quoted verbatim by every refusal that raises it.
pub const USAGE: &str = "Usage: ae doctor [--refresh [all|<session>]]";

/// The `_shims-render` usage line.
pub const SHIMS_USAGE: &str = "Usage: _shims-render <session-dir>";

/// The `_check-deps` usage line.
pub const CHECK_DEPS_USAGE: &str = "Usage: _check-deps";

/// The `_check-deps` refusal for a missing tmux.
pub const NO_TMUX: &str =
    "Error: tmux not found in PATH. Install tmux or run 'ae doctor' for details.";

/// How a row reads, and what it costs the exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Nothing to do.
    Ok,
    /// Worth knowing; the exit code is unaffected.
    Warn,
    /// A broken installation.
    Fail,
}

impl Level {
    /// The word the row prints.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

/// One report row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// How it reads.
    pub level: Level,
    /// The subject — the second column.
    pub label: String,
    /// The detail — the free-text remainder, always last.
    pub detail: String,
}

/// The whole report: the rows, in the order they were found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    rows: Vec<Row>,
}

impl Report {
    /// Append one row.
    pub fn push(&mut self, level: Level, label: &str, detail: &str) {
        self.rows.push(Row {
            level,
            label: label.to_owned(),
            detail: detail.to_owned(),
        });
    }

    /// Every row, in order.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// How many rows are `FAIL`.
    #[must_use]
    pub fn failures(&self) -> usize {
        self.count(Level::Fail)
    }

    /// How many rows are `WARN`.
    #[must_use]
    pub fn warnings(&self) -> usize {
        self.count(Level::Warn)
    }

    fn count(&self, level: Level) -> usize {
        self.rows.iter().filter(|row| row.level == level).count()
    }

    /// The document — the `ae doctor` header, the rows in their
    /// `%-5s %-14s %s` columns, and the summary line.
    #[must_use]
    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut text = String::from("ae doctor\n\n");
        for row in &self.rows {
            text.push_str(&render_row(row));
        }
        text.push('\n');
        let _ = writeln!(
            text,
            "Summary: {} failure(s), {} warning(s)",
            self.failures(),
            self.warnings()
        );
        text
    }

    /// `0` with no failure, `1` with any.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        if self.failures() == 0 { 0 } else { EXIT_FAILED }
    }
}

/// One row in those columns.
fn render_row(row: &Row) -> String {
    format!(
        "{:<5} {:<14} {}\n",
        row.level.as_str(),
        row.label,
        row.detail
    )
}

/// One ae-owned server's input-map verdict, as `ae doctor` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingsFacts {
    /// How the server is named back (`-L ae`, `-S …`).
    pub server: String,
    /// The tmux that answered there.
    pub version: String,
    /// The verdict.
    pub status: BindingsStatus,
}

/// The verdict on one server's key tables and Ghostty hyperlink entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingsStatus {
    /// Every expected key is bound to this ae, no stale one lingers, and
    /// the entry is present.
    Intact,
    /// One problem for a missing entry and one per broken key:
    /// `missing <table> <key>`, `<table> <key>
    /// is bound to a foreign command`, `<table> <key> is bound by another ae:
    /// <word>`, `stale <table> <key> is still bound`.
    Broken(Vec<String>),
    /// Below the floor, or a key table or terminal feature read failed.
    Unreadable {
        /// Why, in the row's own words.
        why: String,
    },
}

/// What one session's record says about the binaries it was built against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFacts {
    /// The session name — the state directory's leaf.
    pub name: String,
    /// Whether it is live on its OWN recorded server.
    pub live: bool,
    /// The session's own recorded server — `Ambient` when the record names
    /// none, which the bindings check never reads.
    pub server: crate::inventory::ServerId,
    /// `ae_core` — the pinned core path, empty when unset.
    pub core_bin: String,
    /// Whether that path is an executable file right now.
    pub core_usable: bool,
    /// `ae_core_version` — the version the pinned core reported, empty when
    /// unset.
    pub core_version: String,
    /// `ae_version` — the glue version that built the session, empty when
    /// unset.
    pub glue_version: String,
    /// When this session last did something only a LIVE session does — the
    /// evidence a reboot refusal rests on. See
    /// [`crate::inventory::last_live`].
    pub last_live: crate::tmux::Evidence,
}

/// One LIVE seat: what its records say, and what its pane was observed to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatFacts {
    /// The session the seat belongs to.
    pub session: String,
    /// `seat.<slot>`.
    pub agent: String,
    /// The pane stamped with the seat's slot, empty when none was found.
    pub pane: String,
    /// `agent_bin.<slot>`, empty when unrecorded.
    pub binary: String,
    /// `profile.<slot>`, empty when unrecorded.
    pub profile: String,
    /// The reading — `Unknown` when the pane could not be found or read.
    pub observed: crate::procs::Observed,
    /// What the seat's last tool start measured of its harness
    /// and whether it exceeds the measured release.
    pub version: Option<(String, bool)>,
}

/// One `[profiles]` entry, as the report needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileFacts {
    /// The profile key.
    pub profile: String,
    /// The launch command as configured — kept so an unextractable one can be
    /// quoted back.
    pub command: String,
    /// The executable word, or `None` when the command carries none.
    pub executable: Option<String>,
    /// Whether that word resolves on `PATH`.
    pub resolves: bool,
    /// Why client expansion failed before an executable could be inspected.
    pub resolution_error: Option<String>,
}

/// How old a Claude scope's newest quota reading may be before the report
/// names the scope: auto reseat judges a scope by its freshest reading, and a
/// statusline feed lands on every prompt, so an hour without one means nothing
/// is feeding it.
pub const QUOTA_READING_MAX_AGE_SECS: i64 = 60 * 60;

/// One Claude quota scope, as `ae quota` lists it, and the newest reading held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaScopeFacts {
    /// The scope's name — its client labels, else its config home.
    pub scope: String,
    /// When its newest window was observed, epoch seconds; `None` for no reading.
    pub seen: Option<i64>,
}

/// Everything the report is a function of, read exactly once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The version of the binary answering.
    pub version: String,
    /// The binary answering — `current_exe()`, which IS the public `ae`, so this
    /// is the resolved core path the operator wants to see.
    pub core: Option<PathBuf>,
    /// Whether that binary is WRITABLE.
    pub core_writable: Option<bool>,
    /// Whether this binary was PUBLISHED by the installer — the shape that
    /// makes a writable core a deviation rather than the normal state.
    pub core_published: bool,
    /// `tmux`, resolved on `PATH`.
    pub tmux: Option<PathBuf>,
    /// WHICH tmux would run ae's surfaces, and what it answered — the floor
    /// row's whole input.
    pub tmux_floor: crate::tmux_floor::Probe,
    /// `git`, resolved on `PATH`.
    pub git: Option<PathBuf>,
    /// The global config file this invocation reads.
    pub config: PathBuf,
    /// Why the config could not be read as identity v2, when it could not.
    pub config_error: Option<String>,
    /// The project override the config reader layered over the global one — the
    /// named `--local`, else `<cwd>/.ae/config` — and only when the read
    /// succeeded; a refused read leaves `None` and a `config` failure.
    pub local_config: Option<PathBuf>,
    /// The instant the quota readings below were judged at, epoch seconds.
    pub now: i64,
    /// Every Claude quota scope `ae quota` lists, with its newest reading.
    pub quota: Vec<QuotaScopeFacts>,
    /// `[workspace] main`.
    pub main: Option<String>,
    /// The startup workers or the reason a single lead needs none.
    pub workers: Option<String>,
    /// The raw global `[workspace] fleet_order`, or `""` when the human set none.
    pub fleet_order: String,
    /// Why that line could not be read at all, when it could not — a BROKEN LINE
    /// loses the whole key, and silence reads like choosing no order.
    pub fleet_order_error: Option<String>,
    /// The profile inventory, sorted by key.
    pub profiles: Vec<ProfileFacts>,
    /// When this host booted, epoch seconds — the other half of that evidence.
    pub boot: Option<i64>,
    /// `<AE_HOME>/sessions`.
    pub sessions_dir: PathBuf,
    /// `<AE_HOME>/worktrees`.
    pub worktrees_dir: PathBuf,
    /// Every durable session, in name order.
    pub sessions: Vec<SessionFacts>,
    /// Every seat of a LIVE session, in session then roster order.
    pub seats: Vec<SeatFacts>,
    /// `<session>:<agent>` and the class of each damaged observed record or
    /// launch baseline, live or stopped.
    pub damaged_records: Vec<String>,
    /// The input-map verdict per ae-owned server that answered — empty when
    /// none did, which reads as one neutral row, never a warning.
    pub bindings: Vec<BindingsFacts>,
    /// Whether every profile has an auto-reseat exit off its own account.
    pub reseat_cover: ReseatCover,
    /// What the lead floor's config says (#309).
    pub reseat_floor: ReseatFloor,
}

/// The `workspace.fleet_order` row: the human's chosen strip order, and the ONE
/// place ae says an entry of it went nowhere — the strip stays silent, because a
/// typo there must never cost anyone their status line. Three things earn the
/// warning: an illegal session name, a name repeated after it already placed,
/// and a name matching no durable record, which is the typo the allowlist cannot
/// catch (`aedve` is perfectly legal). A recorded session that is merely STOPPED
/// is never flagged: coming back the same way across restarts is the point.
fn fleet_order_row(facts: &Facts, out: &mut Report) {
    // A BROKEN LINE outranks everything below: the key is gone, and "no chosen
    // order" would describe a choice the human never made.
    if let Some(why) = &facts.fleet_order_error {
        out.push(Level::Warn, "workspace.fleet_order", why);
        return;
    }
    if facts.fleet_order.trim().is_empty() {
        out.push(
            Level::Ok,
            "workspace.fleet_order",
            "no chosen order — the fleet strip is in creation order",
        );
        return;
    }
    let (names, mut ignored) = crate::config::fleet_order_entries(&facts.fleet_order);
    let placed: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            let recorded = facts.sessions.iter().any(|session| session.name == *name);
            if !recorded {
                ignored.push((*name).to_owned());
            }
            recorded
        })
        .collect();
    let detail = placed.join(", ");
    if ignored.is_empty() {
        out.push(Level::Ok, "workspace.fleet_order", &detail);
    } else {
        let detail = if detail.is_empty() {
            format!(
                "no entry named a session ae has a record of; ignored: {}",
                ignored.join(", ")
            )
        } else {
            format!("{detail} — ignored: {}", ignored.join(", "))
        };
        out.push(Level::Warn, "workspace.fleet_order", &detail);
    }
}

/// The report for `facts` — pure, so every row is testable without a machine.
#[must_use]
pub fn report(facts: &Facts) -> Report {
    let mut out = Report::default();
    install_rows(facts, &mut out);
    quota_feed_rows(facts, &mut out);
    reseat_cover_rows(&facts.reseat_cover, &mut out);
    reseat_floor_rows(&facts.reseat_floor, &mut out);
    session_rows(facts, &mut out);
    seat_identity_rows(&facts.seats, &mut out);
    seat_version_rows(&facts.seats, &mut out);
    for damaged in &facts.damaged_records {
        out.push(Level::Warn, "seat-records", damaged);
    }
    bindings_rows(facts, &mut out);
    out
}

/// The `seat-identity` rows: every live seat's RECORDS against what its pane
/// was observed to run.
///
/// DIAGNOSIS ONLY. A seat's identity is its records, which is what keeps a
/// stop from ending a tool nobody proved; doctor never rewrites one. What it
/// owes a human is the disagreement a verb would otherwise refuse without
/// explaining — and the COVERAGE, because a seat it could not read is not a
/// seat it checked.
fn seat_identity_rows(seats: &[SeatFacts], out: &mut Report) {
    use crate::procs::Observed;
    if seats.is_empty() {
        return;
    }
    let (mut matched, mut disagree) = (0_usize, 0_usize);
    let mut uncovered: Vec<String> = Vec::new();
    for seat in seats {
        let name = format!("{}:{}", seat.session, seat.agent);
        let tools = match &seat.observed {
            Observed::Harness(tools) => tools,
            Observed::Shell => {
                uncovered.push(format!("{name} at a shell"));
                continue;
            }
            Observed::Unrecognised(word) => {
                uncovered.push(format!("{name} runs '{word}'"));
                continue;
            }
            Observed::Unknown => {
                uncovered.push(format!("{name} unreadable"));
                continue;
            }
        };
        if !crate::procs::harness_disagrees(tools, &seat.binary) {
            matched += 1;
            continue;
        }
        disagree += 1;
        let names: Vec<&str> = tools.iter().map(|tool| tool.as_str()).collect();
        out.push(
            Level::Warn,
            "seat-identity",
            &format!(
                "{name} (pane {}) records {} ({}); its pane runs {}",
                seat.pane,
                blank(&seat.binary),
                if seat.profile.is_empty() {
                    "no profile".to_owned()
                } else {
                    format!("profile '{}'", seat.profile)
                },
                names.join(" and ")
            ),
        );
    }
    if disagree > 0 {
        out.push(
            Level::Warn,
            "seat-identity-hint",
            "records are a seat's identity and doctor never rewrites them: reseat and relaunch \
             refuse such a seat — end the other tool in its pane, then reseat to the profile you \
             want",
        );
    }
    let verdict = match (matched + disagree, disagree) {
        (0, _) => String::new(),
        (_, 0) => "; every checked seat runs the tool it records".to_owned(),
        _ => format!("; {matched} run(s) the tool it records, {disagree} disagree"),
    };
    let coverage = if uncovered.is_empty() {
        String::new()
    } else {
        format!("; uncovered: {}", uncovered.join(", "))
    };
    out.push(
        Level::Ok,
        "seat-identity",
        &format!(
            "{} of {} live seat(s) checked{verdict}{coverage}",
            matched + disagree,
            seats.len()
        ),
    );
}

/// The `seat-version` rows: each live seat's harness release as its last tool
/// start measured it, beside the release the frozen fixtures prove for that
/// tool (`claude 2.1.330 (measured 2.1.330)`). A seat with no recorded
/// measurement has no row: ae never asked (`[workspace] version_probe` is off
/// by default), and silence is not a reading. A newer release may change the screen.
fn seat_version_rows(seats: &[SeatFacts], out: &mut Report) {
    for seat in seats {
        if let Some((cell, newer)) = &seat.version {
            let mut detail = format!("{}:{} {cell}", seat.session, seat.agent);
            let level = if *newer {
                detail.push_str(" — newer than the measured release; ae may misread its screen");
                Level::Warn
            } else {
                Level::Ok
            };
            out.push(level, "seat-version", &detail);
        }
    }
}

/// What ae cannot establish about a `#` model request, said beside the profile.
const REQUEST_UNVERIFIED: &str = "effective variant and availability cannot be verified; \
                                  native saved preferences or a session selection may override it";

/// The detail of an `agent:<profile>` row whose executable resolves: the
/// executable, and for an `OpenCode` command whose model word carries a `#` the
/// current profile's request, quoted, with what ae cannot verify about it. It
/// reads the resolved profile only, never the seat or the state `OpenCode` keeps.
fn agent_detail(exec: &str, command: &str) -> String {
    let Some(model) = crate::launch_cmd::requested_model(command) else {
        return exec.to_owned();
    };
    format!("{exec}; current profile requests {model:?}; {REQUEST_UNVERIFIED}")
}

/// The rows about the INSTALL: the binary, its dependencies, its config.
fn install_rows(facts: &Facts, out: &mut Report) {
    out.push(Level::Ok, "ae", &format!("version {}", facts.version));
    match (&facts.core, facts.core_writable.filter(|_| facts.core_published)) {
        (Some(path), Some(true)) => out.push(
            Level::Warn,
            "core",
            &format!(
                "{} is writable — the installer publishes it read-only (0555), and every session helper is a symlink to it, so one stray redirection truncates the binary every session on this machine is bound to",
                path.display()
            ),
        ),
        (Some(path), _) => out.push(Level::Ok, "core", &path.display().to_string()),
        (None, _) => out.push(Level::Warn, "core", "this binary cannot name its own path"),
    }

    for (label, found) in [("tmux", &facts.tmux), ("git", &facts.git)] {
        match found {
            Some(path) => out.push(Level::Ok, label, &path.display().to_string()),
            None => out.push(Level::Fail, label, &format!("{label} not found in PATH")),
        }
    }

    // WARN, never FAIL: an ae below the floor still lists, reports and upgrades
    // itself, and a FAIL here would make `ae doctor` exit non-zero on a machine
    // whose install is perfectly sound.
    let floor = &facts.tmux_floor;
    out.push(
        match floor.verdict() {
            crate::tmux_floor::Verdict::Ok => Level::Ok,
            _ => Level::Warn,
        },
        "tmux-floor",
        &crate::tmux_floor::row_detail(floor),
    );
    if let Some(detail) = crate::tmux_floor::menu_advisory(floor) {
        out.push(Level::Warn, "tmux-menus", &detail);
    }

    if let Some(why) = &facts.config_error {
        out.push(Level::Fail, "config", why);
    } else {
        out.push(Level::Ok, "config", &facts.config.display().to_string());
    }
    // WARN, and only when there is one: a file beyond the global config changes
    // routing for every launch from here, and nothing else says so.
    if let Some(path) = &facts.local_config {
        out.push(
            Level::Warn,
            "local-config",
            &format!(
                "{} is read over the global config — its keys win for launches from here",
                path.display()
            ),
        );
    }

    match &facts.main {
        Some(main) => out.push(Level::Ok, "workspace.main", main),
        None => out.push(Level::Fail, "workspace.main", "not set in config"),
    }
    match &facts.workers {
        Some(workers) => out.push(Level::Ok, "workspace.workers", workers),
        None => out.push(
            Level::Warn,
            "workspace.workers",
            "no startup workers configured",
        ),
    }

    fleet_order_row(facts, out);

    if facts.profiles.is_empty() {
        out.push(Level::Fail, "profiles", "no [profiles] entries found");
    } else {
        for profile in &facts.profiles {
            let label = format!("agent:{}", profile.profile);
            if let Some(why) = &profile.resolution_error {
                out.push(Level::Fail, &label, why);
                continue;
            }
            match (&profile.executable, profile.resolves) {
                (None, _) => out.push(
                    Level::Fail,
                    &label,
                    &format!("could not determine executable from '{}'", profile.command),
                ),
                (Some(exec), true) => {
                    let detail = agent_detail(exec, &profile.command);
                    out.push(Level::Ok, &label, &detail);
                }
                (Some(exec), false) => {
                    out.push(Level::Fail, &label, &format!("command '{exec}' not found"));
                }
            }
        }
    }
}

/// The `quota-feed` rows: one WARN per Claude quota scope whose newest reading
/// is absent or older than [`QUOTA_READING_MAX_AGE_SECS`]. Auto reseat's
/// headroom trigger acts on a reading, so a scope without one is a seat that
/// moves only AFTER it hits its limit — and nothing else tells the human. A
/// WARN never costs the exit code, and a tool ae cannot read says nothing here.
fn quota_feed_rows(facts: &Facts, out: &mut Report) {
    for scope in &facts.quota {
        let age = scope.seen.map(|seen| facts.now.saturating_sub(seen));
        let why = match age {
            None => "has no quota reading".to_owned(),
            Some(age) if age > QUOTA_READING_MAX_AGE_SECS => {
                format!("last quota reading is {} old", crate::brief::age(Some(age)))
            }
            Some(_) => continue,
        };
        out.push(
            Level::Warn,
            "quota-feed",
            &format!(
                "{} {why} — auto reseat cannot see its headroom; pipe the statusline payload to 'ae _quota-feed' (docs/reference/commands.md, Feed Claude quota from your statusline)",
                scope.scope
            ),
        );
    }
}

const ORCHESTRATOR_ONLY: &str = "skipped (auto_reseat orchestrator only at a usage limit)";

/// What `ae doctor` knows about auto reseat's cover: a profile has it when a
/// candidate leaves its own account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReseatCover {
    /// `[workspace] auto_reseat` is off, so nothing is judged.
    Off,
    /// The default judges no other seat's cover.
    Orchestrator,
    /// Every `[profiles]` entry, in config order.
    Judged(Vec<crate::autoreseat::ProfileCover>),
}

/// What `ae doctor` knows about the lead floor (#309) of auto reseat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReseatFloor {
    /// `[workspace] auto_reseat` is off, so nothing is judged.
    Off,
    /// The default moves no leads.
    Orchestrator,
    /// The floor as written and what the config said about it.
    Judged {
        /// `auto_reseat_lead_floor` as judged.
        floor: crate::autoreseat::FloorSetting,
        /// Usable `[model_tiers]` rows.
        tiers: usize,
        /// One line per unusable floor, ignored or conflicting tier row.
        notes: Vec<String>,
    },
}

/// The `reseat-floor` rows: one WARN per config problem of the floor, because
/// an unusable floor or a conflicting tier makes a lead seat refuse a move
/// that the human expects, and nothing else says so before a limit hits. A
/// WARN never costs the exit code.
fn reseat_floor_rows(floor: &ReseatFloor, out: &mut Report) {
    use crate::autoreseat::FloorSetting;
    const LABEL: &str = "reseat-floor";
    let ReseatFloor::Judged {
        floor,
        tiers,
        notes,
    } = floor
    else {
        let why = if *floor == ReseatFloor::Orchestrator {
            ORCHESTRATOR_ONLY
        } else {
            "skipped (auto_reseat off)"
        };
        out.push(Level::Ok, LABEL, why);
        return;
    };
    for note in notes {
        out.push(Level::Warn, LABEL, note);
    }
    if !notes.is_empty() {
        return;
    }
    let detail = match floor {
        FloorSetting::None => "no lead floor set".to_owned(),
        FloorSetting::At(at) => format!("lead floor {at}, {tiers} model tier row(s)"),
        FloorSetting::Unusable(why) => format!("lead floor unusable: {why}"),
    };
    out.push(Level::Ok, LABEL, &detail);
}

/// The `reseat-cover` rows. A profile with no exit off its account is a seat
/// a usage limit strands — nothing else tells the operator, and the cause is
/// the account running dry, so the WARNs are one row per ACCOUNT, naming every
/// profile on it and one `[auto_reseat]` line as an example (a row covers the
/// profile it is keyed by, so each name needs its own). A profile ae cannot
/// prove an exit for is never counted as covered: it is its own row, saying
/// whose account could not be named. A WARN never costs the exit code.
fn reseat_cover_rows(cover: &ReseatCover, out: &mut Report) {
    use crate::autoreseat::{Cover, Doubt};
    const LABEL: &str = "reseat-cover";
    #[derive(PartialEq)]
    enum Kind {
        Bare,
        Own,
        Candidate,
    }
    let found = match cover {
        ReseatCover::Orchestrator => {
            out.push(Level::Ok, LABEL, ORCHESTRATOR_ONLY);
            return;
        }
        ReseatCover::Off => {
            out.push(Level::Ok, LABEL, "skipped (auto_reseat off)");
            return;
        }
        ReseatCover::Judged(found) if found.is_empty() => {
            out.push(Level::Ok, LABEL, "no profile to judge");
            return;
        }
        ReseatCover::Judged(found) => found,
    };
    let mut groups: Vec<(
        Kind,
        &crate::autoreseat::Scope,
        Vec<&crate::autoreseat::ProfileCover>,
    )> = Vec::new();
    for one in found {
        let kind = match &one.cover {
            Cover::Exit(_) => continue,
            Cover::Bare => Kind::Bare,
            Cover::Unproven(Doubt::Own) => Kind::Own,
            Cover::Unproven(Doubt::Candidate) => Kind::Candidate,
        };
        match groups
            .iter_mut()
            .find(|(taken, scope, _)| *taken == kind && **scope == one.scope)
        {
            Some((_, _, members)) => members.push(one),
            None => groups.push((kind, &one.scope, vec![one])),
        }
    }
    if groups.is_empty() {
        out.push(
            Level::Ok,
            LABEL,
            &format!(
                "all {} profile(s) have an exit off their own account",
                found.len()
            ),
        );
        return;
    }
    for (kind, scope, members) in groups {
        let label = scope.label();
        let count = members.len();
        let names: Vec<&str> = members.iter().map(|one| one.profile.as_str()).collect();
        let names = names.join(", ");
        let first = members[0];
        let add = (!first.suggested.is_empty()).then(|| {
            format!(
                "add under [auto_reseat], e.g. {} = {}",
                first.profile,
                first.suggested.join(", ")
            )
        });
        let detail = match kind {
            Kind::Bare => format!(
                "{label}: {count} profile(s) have no exit off this account: {names} — {}",
                add.unwrap_or_else(|| {
                    "no profile in [profiles] runs on another account, add one first".to_owned()
                })
            ),
            Kind::Own => format!(
                "{label}: {count} profile(s) cannot prove an exit off this account — their own \
                 account is not provable: {names}{}",
                add.map(|line| format!(" — {line}")).unwrap_or_default()
            ),
            Kind::Candidate => format!(
                "{label}: {count} profile(s) cannot prove an exit off this account — a \
                 candidate's account is not provable: {names}{}",
                add.map(|line| format!(" — {line}")).unwrap_or_default()
            ),
        };
        out.push(Level::Warn, LABEL, &detail);
    }
}

/// The rows about the STATE ROOT: where it is, what is in it, and whether each
/// session's recorded binaries agree with the one answering.
fn session_rows(facts: &Facts, out: &mut Report) {
    out.push(
        Level::Ok,
        "sessions",
        &facts.sessions_dir.display().to_string(),
    );
    out.push(
        Level::Ok,
        "worktrees",
        &facts.worktrees_dir.display().to_string(),
    );

    reboot_rows(facts, out);

    // Orphans: state on disk with no running session.
    let orphans: Vec<&str> = facts
        .sessions
        .iter()
        .filter(|session| !session.live)
        .map(|session| session.name.as_str())
        .collect();
    if orphans.is_empty() {
        out.push(Level::Ok, "orphans", "no stopped or orphaned session dirs");
    } else {
        out.push(
            Level::Warn,
            "orphans",
            &format!(
                "{} session dir(s)/worktree(s) with no running session: {}",
                orphans.len(),
                orphans.join(", ")
            ),
        );
        out.push(
            Level::Warn,
            "orphans-hint",
            "resume with 'ae <name>' or finish teardown with 'ae end <name> --keep-history'",
        );
    }

    // The core is REQUIRED, so a session with no usable pin refuses every
    // core-owned command — `end` included, which leaves it unendable.
    let unbound: Vec<&str> = facts
        .sessions
        .iter()
        .filter(|session| {
            session.core_bin.is_empty() || session.core_version.is_empty() || !session.core_usable
        })
        .map(|session| session.name.as_str())
        .collect();
    if !unbound.is_empty() {
        out.push(
            Level::Warn,
            "core-pin",
            &format!(
                "session {} has no core bound; end/archive will refuse",
                unbound.join(", ")
            ),
        );
        out.push(
            Level::Warn,
            "core-pin-hint",
            "repair with 'ae doctor --refresh'",
        );
    }

    // The pin is a PAIR, and a helper that finds a core whose version is not
    // the pinned one refuses it.
    let drifted: Vec<String> = facts
        .sessions
        .iter()
        .filter(|session| {
            let core = !session.core_version.is_empty() && session.core_version != facts.version;
            let glue = !session.glue_version.is_empty() && session.glue_version != facts.version;
            core || glue
        })
        .map(|session| {
            format!(
                "{} (core {}, glue {})",
                session.name,
                blank(&session.core_version),
                blank(&session.glue_version)
            )
        })
        .collect();
    if !drifted.is_empty() {
        out.push(
            Level::Warn,
            "core-version",
            &format!(
                "this core is {}; pinned elsewhere: {}",
                facts.version,
                drifted.join(", ")
            ),
        );
        out.push(
            Level::Warn,
            "core-version-hint",
            "repair with 'ae doctor --refresh'",
        );
    }
}

/// Compare the expected set against `(table, entries)` pairs as `list-keys`
/// printed them — the pure half of the check, so every verdict is testable
/// without a server. One problem string per broken key; empty means intact.
///
/// "ae's" is present-and-names-the-launcher: tmux re-quotes the bound command
/// when it prints it, so byte-equality with the owner's argv would couple this
/// check to tmux's serializer. The launcher is the executable word — the
/// command link for an installed ae, the core path for a checkout.
fn compare_bindings(
    expected: &[crate::session_tmux::ExpectedBinding],
    listed: &[(String, Vec<crate::tmux::KeyBinding>)],
    launcher: &str,
) -> Vec<String> {
    let mut problems = Vec::new();
    for entry in expected {
        let name = format!("{} {}", entry.table, entry.key);
        let command = listed
            .iter()
            .find(|(table, _)| *table == entry.table)
            .and_then(|(_, keys)| keys.iter().find(|listed| listed.key == entry.key))
            .map(|listed| listed.command.as_str());
        match (command, entry.absent) {
            (Some(_), true) => problems.push(format!("stale {name} is still bound")),
            (Some(command), false) if entry.names_launcher && !command.contains(launcher) => {
                match another_ae_word(command) {
                    Some(word) => {
                        problems.push(format!("{name} is bound by another ae: {word}"));
                    }
                    None => problems.push(format!("{name} is bound to a foreign command")),
                }
            }
            // A launcher-less entry whose command IS the contract (the
            // mode-table wheel map): matched exactly, so stock tmux's own
            // `select-pane` pair reads as not-ae rather than Intact.
            (Some(command), false)
                if entry
                    .exact_command
                    .as_deref()
                    .is_some_and(|expected| expected != command) =>
            {
                problems.push(format!("{name} is bound to a foreign command"));
            }
            // A present launcher-less entry with no exact command (the 3.4
            // Down pair) is presence-checked: its command names no launcher by
            // design.
            (Some(_), false) | (None, true) => {}
            (None, false) => problems.push(format!("missing {name}")),
        }
    }
    problems
}

/// The executable word of ANOTHER ae's launcher named in `command`, if any.
///
/// Cheap token scan: a word whose basename is `ae` or `ae-core` beside one of
/// ae's own subcommand words. Requiring both keeps a stray `ae` word — or a
/// foreign command merely mentioning one — from reading as another ae.
fn another_ae_word(command: &str) -> Option<String> {
    if !command.contains("orchestrator") && !command.contains("_session-menu") {
        return None;
    }
    command.split_whitespace().find_map(|token| {
        let word = token.trim_matches(|ch| ch == '\'' || ch == '"');
        let base = word.rsplit('/').next().unwrap_or_default();
        (base == "ae" || base == "ae-core").then(|| word.to_owned())
    })
}

/// One input map per ae-owned server that answered. Only the server setting
/// is known, so the advice to reattach is conditional. Report only — doctor
/// repairs nothing. Warn, never Fail.
fn bindings_rows(facts: &Facts, out: &mut Report) {
    if facts.bindings.is_empty() {
        out.push(
            Level::Ok,
            "tmux.bindings",
            "no reachable ae-owned server — nothing to check",
        );
        return;
    }
    for found in &facts.bindings {
        match &found.status {
            BindingsStatus::Intact => out.push(
                Level::Ok,
                "tmux.bindings",
                &format!(
                    "{}: status-line clicks and the picker hotkey are bound to this ae (tmux {}). \
                     terminal-features: xterm-ghostty:hyperlinks present. \
                     If you attached before the entry was added, detach and reattach.",
                    found.server, found.version
                ),
            ),
            BindingsStatus::Broken(problems) => out.push(
                Level::Warn,
                "tmux.bindings",
                &format!(
                    "{}: reassert with 'ae <session>' or 'ae upgrade' — {}",
                    found.server,
                    problems.join("; ")
                ),
            ),
            BindingsStatus::Unreadable { why } => out.push(
                Level::Warn,
                "tmux.bindings",
                &format!("{}: key bindings unreadable ({why})", found.server),
            ),
        }
    }
}

/// An empty recorded version reads as `-`, never as a blank column.
fn blank(value: &str) -> &str {
    if value.is_empty() { "-" } else { value }
}

/// The executable word of a launch command, skipping a leading `env` and any
/// `VAR=val` prefix.
#[must_use]
pub fn executable_of(command: &str) -> Option<String> {
    crate::launch_cmd::split_binary(command).map(|split| split.binary)
}

/// Resolve `program` the way `command -v` does: an absolute or relative name
/// with a `/` is taken as given, anything else is looked up along `PATH`.
#[must_use]
pub fn resolve_on_path(program: &str) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_executable_file(&path).then_some(path);
    }
    let raw = search_path()?;
    std::env::split_paths(&raw)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable_file(candidate))
}

#[allow(
    clippy::disallowed_methods,
    reason = "a door: doctor resolves dependencies along PATH and login-start preserves their directory order"
)]
pub(crate) fn search_path() -> Option<std::ffi::OsString> {
    std::env::var_os("PATH")
}

/// Whether anyone may WRITE `path` — `None` when it cannot be classified.
fn is_writable(path: &Path) -> Option<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: doctor reports whether the published core is still read-only, which is a fact about the file's mode — see clippy.toml"
    )]
    let probe = std::fs::symlink_metadata(path);
    probe
        .ok()
        .map(|meta| meta.permissions().mode() & 0o222 != 0)
}

/// Whether `path` is a file anyone may execute.
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the executable-bit half of `command -v` — see clippy.toml"
    )]
    let probe = std::fs::metadata(path);
    probe.is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Every `[profiles]` profile's auto-reseat cover. The switch and the map are
/// the GLOBAL file's, as the watchdog reads them; the profiles are the layered
/// ones, as a move resolves them.
fn reseat_cover_facts(
    identity: &crate::config::IdentityConfig,
    settings: &crate::autoreseat::Settings,
    home: Option<&Path>,
) -> ReseatCover {
    if settings.switch == crate::autoreseat::Switch::Orchestrator {
        return ReseatCover::Orchestrator;
    }
    crate::autoreseat::leg::covers(identity, settings, home)
        .map_or(ReseatCover::Off, ReseatCover::Judged)
}

/// The lead floor as the global file writes it, judged as the watchdog reads it.
fn reseat_floor_facts(settings: &crate::autoreseat::Settings) -> ReseatFloor {
    if settings.switch == crate::autoreseat::Switch::Orchestrator {
        return ReseatFloor::Orchestrator;
    }
    if settings.switch == crate::autoreseat::Switch::Off {
        return ReseatFloor::Off;
    }
    ReseatFloor::Judged {
        floor: settings.floor.clone(),
        tiers: settings.tiers.len(),
        notes: settings
            .floor_notes()
            .into_iter()
            .map(str::to_owned)
            .collect(),
    }
}

// Judge identity and layout from the same files. The launch overlay alone
// would silently skip a file it could not read.
fn workspace(
    global: &Path,
    local: Option<&Path>,
) -> Result<(crate::config::IdentityConfig, bool), crate::config::ConfigError> {
    let shared = crate::config::read_selected(global)?;
    let mut layers = vec![(global, shared.as_str())];
    let project;
    if let Some(path) = local {
        project = crate::config::read_selected(path)?;
        layers.push((path, project.as_str()));
    }
    let identity = crate::config::parse_identity_layers(&layers)?;
    let layout = crate::config::workspace_keys_in(&layers, &["layout"]);
    let pair = layout.first().and_then(Option::as_deref) == Some("lead-pair");
    Ok((identity, pair))
}

/// Read every fact the report needs.
#[must_use]
#[allow(
    clippy::too_many_lines,
    reason = "one read per fact, in the order the report prints them"
)]
pub fn gather(root: &Path, global: Option<&Path>, local: Option<&Path>) -> Facts {
    let roots = crate::inventory::Roots::under(root);
    let config = global.map_or_else(|| root.join("config"), Path::to_path_buf);
    let read = workspace(&config, local);
    // Only a read that succeeded read the file: a refused one is the `config`
    // row's failure to name, and its keys decided nothing.
    let local_read = read.as_ref().ok().and(local);
    let (mut config_error, identity, pair) = match read {
        Ok((identity, pair)) => (None, identity, pair),
        Err(why) => (
            Some(
                if matches!(
                    crate::store::source_presence(&config),
                    crate::store::SourcePresence::Absent
                ) {
                    "No config yet. Run: ae init".to_owned()
                } else {
                    why.to_string()
                },
            ),
            crate::config::IdentityConfig::default(),
            false,
        ),
    };
    let home = crate::doors::home();
    let mut profiles: Vec<ProfileFacts> = Vec::with_capacity(identity.profiles.len());
    for (profile, raw) in &identity.profiles {
        let command = match identity.command(profile, home.as_deref()) {
            Ok(Some(command)) => command,
            Ok(None) => continue,
            Err(why) => {
                let why = why.to_string();
                if let Some(existing) = &mut config_error {
                    existing.push_str(" | ");
                    existing.push_str(&why);
                } else {
                    config_error = Some(why.clone());
                }
                profiles.push(ProfileFacts {
                    profile: profile.clone(),
                    command: raw.clone(),
                    executable: None,
                    resolves: false,
                    resolution_error: Some(why),
                });
                continue;
            }
        };
        let executable = executable_of(command.as_str());
        let resolves = executable
            .as_deref()
            .is_some_and(|exec| resolve_on_path(exec).is_some());
        profiles.push(ProfileFacts {
            profile: profile.clone(),
            command: command.into_string(),
            executable,
            resolves,
            resolution_error: None,
        });
    }
    profiles.sort_by(|left, right| left.profile.cmp(&right.profile));

    let core = crate::shape::resolved_exe();
    // GLOBAL only, like `auto_upgrade`, and read before `config` is moved. The
    // RAW reader, not `global_fleet_order`, which folds a broken line into "no
    // order" — correct for the bar, useless for a report.
    let (fleet_order, fleet_order_error) =
        match crate::config::read_global_workspace_key(&config, "fleet_order") {
            Ok(value) => (value.unwrap_or_default(), None),
            Err(why) => (String::new(), Some(why)),
        };
    let sessions = session_facts(root);
    let seats = seat_facts(root, &sessions);
    let bindings = bindings_facts(&sessions, root, &config, core.as_deref());
    let reseat_settings = crate::autoreseat::settings(Some(&config));
    let reseat_cover = reseat_cover_facts(&identity, &reseat_settings, home.as_deref());
    let reseat_floor = reseat_floor_facts(&reseat_settings);
    let now = crate::time::Timestamp::now().epoch();
    let quota = quota_facts(&crate::quota::Inputs {
        home: home.as_deref(),
        global: Some(&config),
        local,
        sessions: Some(roots.sessions()),
        now,
    });
    let main = identity.main.filter(|value| !value.trim().is_empty());
    let workers = match identity.workers.filter(|value| !value.trim().is_empty()) {
        None if config_error.is_none() && main.is_some() && !pair => {
            Some("no startup workers needed for a single lead".to_owned())
        }
        configured => configured,
    };
    Facts {
        version: crate::shape::VERSION.to_owned(),
        core_writable: core.as_deref().and_then(is_writable),
        core_published: matches!(
            crate::shape::current(),
            crate::shape::Shape::Installed { .. }
        ),
        core,
        tmux: resolve_on_path("tmux"),
        // The DECLARED server, not the ambient one: a checkout honours the
        // `AE_TMUX_SERVER` pair, so that is the server a launch from here would
        // land on and the only one whose version answers the operator's
        // question. An ambiguous pair leaves the ambient server, which is what
        // every other command falls back to.
        tmux_floor: crate::transport::observe_tmux_floor(
            &crate::doors::probe_target(
                crate::doors::declared_server(crate::shape::current()).as_ref(),
            )
            .unwrap_or(crate::inventory::ServerId::Ambient),
        ),
        git: resolve_on_path("git"),
        config,
        config_error,
        local_config: local_read.map(Path::to_path_buf),
        now,
        quota,
        main,
        workers,
        fleet_order,
        fleet_order_error,
        profiles,
        sessions_dir: roots.sessions().to_owned(),
        worktrees_dir: roots.worktrees().to_owned(),
        sessions,
        seats,
        damaged_records: damaged_records(root),
        bindings,
        reseat_cover,
        reseat_floor,
        boot: crate::doors::boot_time(crate::shape::current()),
    }
}

/// The Claude scopes `ae quota` builds, read as it reads them. A config that
/// does not parse already fails its own row, and has no scopes to name.
fn quota_facts(inputs: &crate::quota::Inputs<'_>) -> Vec<QuotaScopeFacts> {
    crate::quota::observe(inputs)
        .map(|observation| {
            observation
                .claude_seen()
                .into_iter()
                .map(|(scope, seen)| QuotaScopeFacts { scope, seen })
                .collect()
        })
        .unwrap_or_default()
}

/// PURE: what doctor may call a seat's reading. A seat is COVERED only when
/// the whole tree was read, its root included, and no harness is left that ae
/// cannot place — the same readings a reseat's stop refuses on.
fn seat_reading(
    probe: Option<&crate::tmux::ObservedPaneProbe>,
    table: Option<&[crate::procs::Proc]>,
) -> crate::procs::Observed {
    probe.map_or(crate::procs::Observed::Unknown, |probe| {
        crate::procs::covered_reading(&probe.command, probe.pid, table)
    })
}

/// Every live session's seats against their panes: ONE process table for the
/// whole run, and one pane read per seat. Reads only — nothing here writes.
fn seat_facts(root: &Path, sessions: &[SessionFacts]) -> Vec<SeatFacts> {
    use crate::procs::Observed;
    if !sessions.iter().any(|session| session.live) {
        return Vec::new();
    }
    let dirs = discovered(root);
    let table = crate::procs::snapshot();
    let mut out = Vec::new();
    for session in sessions.iter().filter(|session| session.live) {
        let Some((_, dir)) = dirs.iter().find(|(name, _)| *name == session.name) else {
            continue;
        };
        let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
        let slots =
            crate::transport::observe_slots(&session.server, &session.name).unwrap_or_default();
        let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        for row in parsed.roster() {
            let pane = slots
                .iter()
                .find(|stamped| stamped.slot == row.slot)
                .map(|stamped| stamped.pane.clone())
                .unwrap_or_default();
            let observed = if pane.is_empty() {
                Observed::Unknown
            } else {
                seat_reading(
                    crate::transport::observe_pane_probe(&session.server, &pane).as_ref(),
                    table.as_deref(),
                )
            };
            out.push(SeatFacts {
                session: session.name.clone(),
                agent: row.name.clone(),
                pane,
                binary: row.binary.clone().unwrap_or_default(),
                profile: row.profile.clone().unwrap_or_default(),
                observed,
                version: crate::session::version_reading_of(
                    &parsed,
                    &row.slot,
                    row.binary.as_deref(),
                ),
            });
        }
    }
    out
}

/// Every seat whose observed record or launch baseline is damaged: such rows
/// are ignored for apply and kept, so this is where a human learns of them.
fn damaged_records(root: &Path) -> Vec<String> {
    use crate::meta::Rows;
    let mut out = Vec::new();
    for (session, dir) in discovered(root) {
        let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
        for row in crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes)).roster() {
            let seat = format!("{session}:{} ({})", row.name, row.slot);
            if let Rows::Damaged(why) = crate::meta::observed_pair(&bytes, &row.slot) {
                out.push(format!(
                    "{seat}: observed model record damaged ({why}) — ignored and kept"
                ));
            }
            if let Rows::Damaged(why) = crate::meta::launched(&bytes, &row.slot) {
                out.push(format!(
                    "{seat}: launch baseline damaged ({why}) — ignored and kept"
                ));
            }
            if let Rows::Damaged(why) = crate::meta::tool_version(&bytes, &row.slot) {
                out.push(format!(
                    "{seat}: version record damaged ({why}) — ignored and kept; the next start rewrites it"
                ));
            }
        }
    }
    out
}

/// The rows behind a reboot refusal: when the host booted, and when each
/// session last did something only a live session does.
///
/// A resume that refuses with "cannot verify whether tmux session '<name>' is
/// absent" is comparing these two numbers, so this is where a human reads them
/// rather than guessing.
fn reboot_rows(facts: &Facts, out: &mut Report) {
    let iso = |epoch: i64| crate::time::Timestamp::from_epoch(epoch).to_string();
    match facts.boot {
        Some(boot) => out.push(Level::Ok, "boot", &format!("host booted {}", iso(boot))),
        None => out.push(
            Level::Warn,
            "boot",
            "this host's boot time could not be read — a session whose tmux socket \
             has vanished cannot be proven gone",
        ),
    }
    for session in &facts.sessions {
        let label = format!("last-live:{}", session.name);
        match (session.last_live, facts.boot) {
            (crate::tmux::Evidence::At(last_live), Some(boot)) if last_live < boot => out.push(
                Level::Ok,
                &label,
                &format!("{} — before this boot", iso(last_live)),
            ),
            (crate::tmux::Evidence::At(last_live), _) => out.push(
                Level::Ok,
                &label,
                &format!("{} — this boot", iso(last_live)),
            ),
            (crate::tmux::Evidence::Silent, _) => out.push(
                Level::Warn,
                &label,
                "no recorded live activity — a vanished tmux socket cannot be proven gone",
            ),
            // DAMAGE, not absence: a record that is there and unreadable is the
            // one a human can actually repair, so it says so rather than
            // rendering as "nothing recorded".
            (crate::tmux::Evidence::Unreadable, _) => out.push(
                Level::Warn,
                &label,
                "a record of this session's own activity is there and could not be read — \
                 a vanished tmux socket cannot be proven gone",
            ),
        }
    }
}

/// Every durable session's record facts, in name order.
fn session_facts(root: &Path) -> Vec<SessionFacts> {
    let mut out: Vec<SessionFacts> = discovered(root)
        .into_iter()
        .map(|(name, dir)| {
            let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
            let core_bin = crate::lifecycle::meta_value(&bytes, "ae_core");
            // Liveness is asked of the session's OWN recorded server.
            let server = match crate::lifecycle::server_of(&bytes) {
                crate::meta::ServerSelector::Positive(selector) => {
                    crate::inventory::ServerId::Selected(selector)
                }
                _ => crate::inventory::ServerId::Ambient,
            };
            SessionFacts {
                live: crate::transport::session_exists(&server, &name),
                server,
                core_usable: !core_bin.is_empty() && is_executable_file(Path::new(&core_bin)),
                core_version: crate::lifecycle::meta_value(&bytes, "ae_core_version"),
                glue_version: crate::lifecycle::meta_value(&bytes, "ae_version"),
                last_live: crate::inventory::last_live(&dir),
                core_bin,
                name,
            }
        })
        .collect();
    out.sort_by(|left, right| left.name.cmp(&right.name));
    out
}

/// Every durable session directory the state root holds, both layouts,
/// first record per name.
fn discovered(root: &Path) -> Vec<(String, PathBuf)> {
    let scan = crate::inventory::durable_records(&crate::inventory::Roots::under(root));
    let mut seen: Vec<(String, PathBuf)> = Vec::new();
    for record in scan.records {
        if !seen.iter().any(|(name, _)| *name == record.name) {
            seen.push((record.name, record.path));
        }
    }
    seen
}

/// The servers the input-map check reads: the running sessions' recorded
/// servers plus this invocation's launch target — the ambient server never.
/// A missing or ambient launch target contributes nothing.
fn bindings_servers(
    sessions: &[SessionFacts],
    default: Option<crate::inventory::ServerId>,
) -> Vec<crate::inventory::ServerId> {
    let mut servers: Vec<crate::inventory::ServerId> = Vec::new();
    for session in sessions.iter().filter(|session| session.live) {
        let crate::inventory::ServerId::Selected(_) = &session.server else {
            continue;
        };
        if !servers.contains(&session.server) {
            servers.push(session.server.clone());
        }
    }
    if let Some(default @ crate::inventory::ServerId::Selected(_)) = default
        && !servers.contains(&default)
    {
        servers.push(default);
    }
    servers
}

/// One row per server: two spellings tmux proves are one socket keep the
/// first (recorded servers precede the default, so a record keeps its own
/// spelling). Unprovable equivalence keeps both rows — truthful. The proof is
/// the fleet's own [`crate::fleet_read::SocketPaths`], no second notion.
fn dedupe_servers(
    servers: Vec<crate::inventory::ServerId>,
    sockets: &mut crate::fleet_read::SocketPaths,
) -> Vec<crate::inventory::ServerId> {
    let mut distinct: Vec<crate::inventory::ServerId> = Vec::new();
    for server in servers {
        if distinct
            .iter()
            .any(|known| sockets.proven_same(known, &server))
        {
            continue;
        }
        distinct.push(server);
    }
    distinct
}

/// The input-map verdict for every server [`bindings_servers`] names —
/// read-only, through the existing tmux door. Only a server that positively
/// ANSWERED earns a row: an absent or unreachable one is skipped, never
/// warned about.
fn bindings_facts(
    sessions: &[SessionFacts],
    root: &Path,
    config: &Path,
    core: Option<&Path>,
) -> Vec<BindingsFacts> {
    let declared = crate::doors::declared_server(crate::shape::current());
    let servers = bindings_servers(sessions, crate::doors::launch_target(declared.as_ref()));
    let mut sockets = crate::fleet_read::SocketPaths::live();
    let servers = dedupe_servers(servers, &mut sockets);
    let mut out = Vec::new();
    for server in &servers {
        let crate::tmux_floor::Probe::Server(found) = crate::transport::observe_tmux_floor(server)
        else {
            continue;
        };
        out.push(check_server_bindings(server, &found, root, config, core));
    }
    out
}

/// Judge one answered server's key tables against the expected set for its
/// own capability — the same probe the launch's assert reads.
fn check_server_bindings(
    server: &crate::inventory::ServerId,
    found: &str,
    root: &Path,
    config: &Path,
    core: Option<&Path>,
) -> BindingsFacts {
    BindingsFacts {
        server: crate::tmux_floor::server_label(server),
        version: found.trim().to_owned(),
        status: judge_server_bindings(server, found, root, config, core),
    }
}

fn judge_server_bindings(
    server: &crate::inventory::ServerId,
    found: &str,
    root: &Path,
    config: &Path,
    core: Option<&Path>,
) -> BindingsStatus {
    let unreadable = |why: String| BindingsStatus::Unreadable { why };
    let probe = crate::tmux_floor::Probe::Server(found.to_owned());
    // `verdict`, not `clears_floor`: doctor REPORTS the floor and refuses
    // nothing, which is why the gate pin does not count this site.
    if probe.verdict() != crate::tmux_floor::Verdict::Ok {
        return unreadable(format!(
            "tmux {found} is below the {} floor ae launches on",
            crate::tmux_floor::REQUIRED
        ));
    }
    let Some(core) = core else {
        return unreadable("this binary cannot name its own path".to_owned());
    };
    let launcher =
        crate::session_tmux::picker_launcher(crate::shape::current(), core, root, config, server);
    let Some(own) = launcher.last() else {
        return unreadable("this ae names no launcher to judge the map by".to_owned());
    };
    let expected = crate::session_tmux::expected_status_bindings(probe.menu_mouse());
    let mut tables: Vec<(String, Vec<crate::tmux::KeyBinding>)> = Vec::new();
    for entry in &expected {
        if tables.iter().any(|(table, _)| *table == entry.table) {
            continue;
        }
        let Some(keys) = crate::transport::observe_key_bindings(server, &entry.table) else {
            return unreadable(format!("list-keys -T {} did not answer", entry.table));
        };
        tables.push((entry.table.clone(), keys));
    }
    let mut problems = compare_bindings(&expected, &tables, own);
    for op in crate::session_tmux::status_bindings_argv(server, &launcher, probe.menu_mouse()) {
        if let Some((query, required)) = op.if_missing_line() {
            let (ok, output) = crate::transport::run_tmux_op(&query);
            if !ok {
                return unreadable("show-options -sv terminal-features did not answer".to_owned());
            }
            if !output.lines().any(|line| line.trim() == required) {
                // Keep the client step visible even when many keys are missing.
                problems.insert(
                    0,
                    format!(
                        "terminal-features missing {required}. \
                         If already attached, detach and reattach after adding the entry"
                    ),
                );
            }
        }
    }
    match problems.as_slice() {
        [] => BindingsStatus::Intact,
        problems => BindingsStatus::Broken(problems.to_vec()),
    }
}

/// What `doctor`'s argv asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Args {
    refresh: Option<String>,
    global: Option<PathBuf>,
    local: Option<PathBuf>,
}

/// Read `doctor`'s flags.
fn parse(tail: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut rest = tail;
    while let [word, after @ ..] = rest {
        match word.as_str() {
            "--refresh" => {
                // The operand is OPTIONAL and defaults to `all`, so a following
                // flag is not swallowed as a session name.
                match after {
                    [target, tail @ ..] if !target.starts_with('-') => {
                        args.refresh = Some(target.clone());
                        rest = tail;
                    }
                    _ => {
                        args.refresh = Some("all".to_owned());
                        rest = after;
                    }
                }
            }
            "--global" | "--local" => match after {
                [value, tail @ ..] => {
                    if word == "--global" {
                        args.global = Some(PathBuf::from(value));
                    } else {
                        args.local = Some(PathBuf::from(value));
                    }
                    rest = tail;
                }
                [] => return Err(word.clone()),
            },
            other => return Err(other.to_owned()),
        }
    }
    Ok(args)
}

/// `doctor [--refresh [all|<session>]] [--global <f>] [--local <f>]` — the
/// whole report, and the refresh when it was asked for.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn run(
    root: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let Ok(args) = parse(tail) else {
        writeln!(err, "{USAGE}")?;
        return Ok(EXIT_USAGE);
    };
    // The two roots are CREATED here: doctor is where a fresh install acquires
    // them.
    let roots = crate::inventory::Roots::under(root);
    let _ = std::fs::create_dir_all(roots.sessions());
    let _ = std::fs::create_dir_all(roots.worktrees());
    if let Err(why) = crate::lifecycle::aliases::prune(root, None) {
        writeln!(
            err,
            "Warning: dangling helper aliases could not all be pruned ({why})."
        )?;
    }

    // The override a launch from here reads, found as every other reader finds
    // it — `--local` names one explicitly.
    let declared = args
        .global
        .or_else(|| crate::doors::declared_config_file(crate::shape::current()));
    let global = declared.clone().unwrap_or_else(|| root.join("config"));
    let local = args
        .local
        .clone()
        .or_else(|| crate::doors::local_config(&crate::doors::cwd(), Some(&global)));
    let facts = gather(root, declared.as_deref(), local.as_deref());
    let mut document = report(&facts);
    let paths = crate::telegram::bridge::Paths::under(root);
    let now = crate::time::Timestamp::now().epoch();
    if let Some(mut line) = crate::cards::doctor_line(&paths, now) {
        let level = if line.starts_with("own card confirmed ") {
            Level::Ok
        } else {
            Level::Warn
        };
        if line.contains("own card") {
            line.push_str(cards_source(root, &facts));
        }
        document.push(level, "cards", &line);
    }
    watchdog_rows(root, &facts, &mut document);
    effort_floor_rows(&global, local.as_deref(), &mut document);
    profile_successor_rows(&global, local.as_deref(), &mut document);
    if let Ok(text) = crate::config::read_selected(&global) {
        for warning in crate::spawn::setups::warnings(&global, &text) {
            document.push(Level::Warn, "setups", &warning);
        }
    }
    let switches = crate::features::load(&global).unwrap_or_default();
    if switches.value(crate::features::Feature::Filestate).0 {
        let dirs = crate::lifecycle::sessions_dir(root);
        for session in &facts.sessions {
            let rows = crate::board::filestate::lines(&dirs.join(&session.name));
            for line in rows.unwrap_or_default() {
                document.push(Level::Ok, &session.name, &line);
            }
        }
    }
    if switches.value(crate::features::Feature::Hookstate).0 {
        let dirs = crate::lifecycle::sessions_dir(root);
        for session in &facts.sessions {
            for line in crate::hookfile::lines(&dirs.join(&session.name)) {
                document.push(Level::Ok, &session.name, &line);
            }
        }
    }
    for warning in switches.warnings(local.as_deref()) {
        document.push(Level::Warn, "features", &warning);
    }
    orchestrator_wake_rows(root, &global, &mut document);
    if let crate::autoupgrade::Policy::Invalid(why) = crate::orchestrator::idle::policy(&global) {
        document.push(
            Level::Warn,
            "workspace.auto_restart_orchestrator",
            &format!(
                "automatic restart is off. Expected on or off, got {}",
                why.escape_debug()
            ),
        );
    }
    account_copy_rows(&global, &mut document);
    variant_rows(&facts.profiles, &mut document);
    append_autoupgrade_status(crate::shape::current(), &mut document);
    crate::login_start::doctor_row(&mut document);
    report_pending_renames(root, &mut document);
    teams_row(root, &mut document);
    let blocked = damaged_rows(root, &mut document);
    if let Some(target) = &args.refresh {
        refresh(root, target, declared.as_deref(), &blocked, &mut document);
    }
    let code = document.exit_code();
    crate::error::with_status(code, write!(out, "{}", document.render()))?;
    Ok(code)
}

fn watchdog_rows(root: &Path, facts: &Facts, out: &mut Report) {
    let dirs = crate::lifecycle::sessions_dir(root);
    for live in facts.sessions.iter().filter(|s| s.live) {
        let path = dirs.join(&live.name);
        let note = crate::watchdog_lifecycle::missing_notice(&live.server, &live.name, &path);
        if let Some(line) = note {
            out.push(Level::Warn, "watchdog", &line);
        }
    }
}

/// The `account-copy` rows: one WARN per `[workspace] account_copy` name no
/// GLOBAL `[clients]` row declares, because such a name never matches and the
/// copy the owner expects between those clients never happens. Nothing when
/// the key lists nothing; a WARN never costs the exit code.
fn account_copy_rows(global: &Path, out: &mut Report) {
    const LABEL: &str = "account-copy";
    let policy = crate::config::global_account_copy(Some(global));
    if policy.listed.is_empty() {
        return;
    }
    let clients = crate::config::read_identity(Some(global), None)
        .map(|config| config.clients)
        .unwrap_or_default();
    let mut unknown = 0;
    for name in &policy.listed {
        if !clients.iter().any(|(label, _)| label == name) {
            unknown += 1;
            out.push(
                Level::Warn,
                LABEL,
                &format!(
                    "account_copy names '{name}', which no global [clients] row declares: it never \
                     matches"
                ),
            );
        }
    }
    if unknown == 0 {
        out.push(
            Level::Ok,
            LABEL,
            &format!("account_copy = {}", policy.listed.join(", ")),
        );
    }
}

/// What the `cards` row adds when no bridge runs: who publishes the card then.
fn cards_source(root: &Path, facts: &Facts) -> &'static str {
    let telegram = |on: &_| crate::telegram_lifecycle::daemon_running(on) == Some(true);
    let mut bridges = facts.sessions.iter().map(|s| telegram(&s.server));
    let dirs = crate::lifecycle::sessions_dir(root);
    let watched = |s: &SessionFacts| {
        let seen = crate::watchdog_lifecycle::observe(&s.server, &s.name, &dirs.join(&s.name));
        matches!(seen, crate::watchdog_lifecycle::Presence::Running(_))
    };
    let own = telegram(&crate::instance::own_server());
    if own || crate::teams_lifecycle::runs(root) || bridges.any(|runs| runs) {
        ""
    } else if facts.sessions.iter().any(watched) {
        "; no running bridge found: a session watchdog publishes, alerts wait for a bridge"
    } else {
        "; no running publisher found: start a session watchdog or a bridge"
    }
}

/// The one `teams` row: off, or runtime, recorded source, halts and reach.
/// The level comes from the state the row reads, never from its words: a
/// bridge that should run and does not, or whose state cannot be read, warns.
fn teams_row(root: &Path, document: &mut Report) {
    let (warns, row) = crate::teams_lifecycle::doctor_verdict(root);
    let detail = row.strip_prefix("teams: ").unwrap_or(&row);
    let level = if warns { Level::Warn } else { Level::Ok };
    document.push(level, "teams", detail);
}

/// Pending rename transactions, if any: each names its phase and the proved
/// retry. Read-only — doctor never converges one itself (`doctor --refresh`
/// acquires no rename powers).
fn report_pending_renames(root: &Path, document: &mut Report) {
    for intent in crate::rename::pending_intents(root) {
        document.push(
            Level::Fail,
            &format!("rename:{}:{}", intent.old_name(), intent.new_name()),
            &format!(
                "rename '{}' → '{}' is in progress at phase '{}' — retry 'ae rename {} {}' to converge it forward",
                intent.old_name(),
                intent.new_name(),
                intent.phase(),
                intent.old_name(),
                intent.new_name()
            ),
        );
    }
    for damaged in crate::rename::pending_damaged(root) {
        let scope = match (&damaged.old, &damaged.new) {
            (Some(old), Some(new)) => format!("for '{old}' → '{new}'"),
            _ => "that names no attributable pair".to_owned(),
        };
        document.push(
            Level::Fail,
            "rename:damaged",
            &format!(
                "a damaged rename carrier {scope} is pending ({}) — repair or remove it by hand; no lifecycle operation may proceed over it",
                damaged.why
            ),
        );
    }
}

/// The `variant:<profile>` rows: one per `OpenCode` profile whose model word
/// asks for a variant, saying whether a saved `model.json` preference shadows
/// it (#310). It judges the command a launch would run, under this shell's
/// environment, and never writes `model.json`.
fn variant_rows(profiles: &[ProfileFacts], document: &mut Report) {
    for profile in profiles {
        if profile.resolution_error.is_some() {
            continue;
        }
        let verdict = crate::opencode_variant::check(&profile.command);
        let Some(row) = crate::opencode_variant::row_text(&verdict) else {
            continue;
        };
        let level = if row.warn { Level::Warn } else { Level::Ok };
        document.push(level, &format!("variant:{}", profile.profile), &row.detail);
    }
}

/// The `effort-floor` rows: one WARN per `[effort_floor]` row the effort
/// policy cannot use, an unknown level or a model no profile pins, because
/// such a row silently keeps the one-step policy. Nothing without a row, and
/// nothing for a config the `config` row already fails. A WARN never costs the
/// exit code.
fn effort_floor_rows(global: &Path, local: Option<&Path>, document: &mut Report) {
    const LABEL: &str = "effort-floor";
    let Ok(identity) = crate::config::read_identity(Some(global), local) else {
        return;
    };
    if identity.effort_floor.is_empty() {
        return;
    }
    let home = crate::doors::home();
    let pinned: Vec<String> = identity
        .profiles
        .iter()
        .filter_map(|(profile, _)| {
            crate::profile::facts(&identity, profile, None, home.as_deref())
                .model
                .known_from(crate::profile::Source::AdapterFlag)
                .cloned()
        })
        .collect();
    let notes = crate::effort::floor_notes(&identity.effort_floor, &pinned);
    if notes.is_empty() {
        let rows = identity.effort_floor.len();
        document.push(
            Level::Ok,
            LABEL,
            &format!("{rows} usable [effort_floor] row(s)"),
        );
    }
    for note in &notes {
        document.push(Level::Warn, LABEL, note);
    }
}

/// The `profile successors` rows: OK with the usable row count, and one WARN
/// per `[profile_successors]` row a resume ignores, in the resume's own note
/// words, judged against the identity a launch from here reads. A project
/// config's section is named as ignored: only the global config declares
/// successors. Nothing without a section. A WARN never costs the exit code.
fn profile_successor_rows(global: &Path, local: Option<&Path>, document: &mut Report) {
    const LABEL: &str = "profile successors";
    let section = crate::successors::SECTION;
    if let Some(local) = local
        && let Ok(text) = crate::config::read_selected(local)
        && !crate::successors::parse_in(local, &text).is_empty()
    {
        document.push(
            Level::Warn,
            LABEL,
            &format!(
                "[{section}] in {} is ignored: only the global config declares successors",
                local.display()
            ),
        );
    }
    let Ok(text) = crate::config::read_selected(global) else {
        return;
    };
    if crate::successors::parse_in(global, &text).is_empty() {
        return;
    }
    let Ok(identity) = crate::config::read_identity(Some(global), local) else {
        return;
    };
    let home = crate::doors::home();
    let table = crate::successors::judged_in(global, &text, &identity, home.as_deref());
    let usable = table.usable();
    if !usable.is_empty() {
        let rows: Vec<String> = usable
            .iter()
            .map(|(source, target)| format!("{source} -> {target}"))
            .collect();
        document.push(
            Level::Ok,
            LABEL,
            &format!("{} usable row(s): {}", rows.len(), rows.join(", ")),
        );
    }
    for note in table.notes() {
        let detail = note.strip_prefix("Note: ").unwrap_or(&note);
        document.push(Level::Warn, LABEL, detail);
    }
}

/// The `orchestrator wake` rows: one WARN per refused `[orchestrator_wake]` row of the
/// global config, in the watchdog's own words, and, while a row applies, one WARN per
/// orchestrator session whose journal holds an open zone-unknown episode (the
/// watchdog's own record, so doctor asks no tmux server). Nothing without a section.
/// A WARN never costs the exit code.
fn orchestrator_wake_rows(root: &Path, global: &Path, document: &mut Report) {
    const LABEL: &str = "orchestrator wake";
    let text = crate::config::read_global_text(global)
        .ok()
        .flatten()
        .unwrap_or_default();
    let schedule = crate::watchdog::schedwake::parse(&text);
    for refusal in &schedule.refused {
        document.push(Level::Warn, LABEL, &refusal.warning());
    }
    if schedule.rows.is_empty() {
        return;
    }
    for (name, dir) in discovered(root) {
        let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
        if crate::meta::meta_agent_role(&bytes) != crate::meta::MetaAgentRole::Role {
            continue;
        }
        let events = crate::watchdog_daemon::read_events(&dir);
        if let Some(open) = crate::watchdog::schedwake::zone_episode(&events) {
            let why = open.summary.as_deref().unwrap_or_default();
            document.push(
                Level::Warn,
                LABEL,
                &format!("session {name} since {}: {why}", open.ts),
            );
        }
    }
}

fn append_autoupgrade_status(shape: &crate::shape::Shape, document: &mut Report) {
    let status = crate::autoupgrade::status(shape);
    for (label, row) in [
        ("auto-upgrade", status.policy),
        ("upgrade-check", status.check),
    ] {
        document.push(
            if row.warning { Level::Warn } else { Level::Ok },
            label,
            &row.detail,
        );
    }
}

/// Return only metadata paths that refresh must leave alone. A damaged
/// journal or memo has no bearing on whether helpers can be refreshed.
fn damaged_rows(root: &Path, report: &mut Report) -> Vec<PathBuf> {
    use crate::{damage, store};
    let mut blocked = Vec::new();
    let before = report.failures();
    for record in
        crate::inventory::durable_meta_records(&crate::inventory::Roots::under(root)).records
    {
        let dir = &record.path;
        let label = format!("damaged:{}", record.name.escape_debug());
        let files = store::open(dir);
        let mut start = None;
        damaged_file(report, &label, &files.events_path(), None, |bytes| {
            let (damage, id) = damage::inspect(bytes, &record.name);
            start = id;
            damage
        });
        damaged_file(report, &label, &files.memo_path(), None, damage::memo);
        if damaged_file(
            report,
            &label,
            &files.meta_path(),
            start.as_deref(),
            |bytes| crate::meta::diagnosed(bytes).1,
        ) {
            blocked.push(record.path);
        }
    }
    if report.failures() > before {
        report.push(
            Level::Warn,
            "damaged-hint",
            "stop the session if you can, then correct the line in an editor; in memo.tsv and \
             events.jsonl you can also delete it. The conversations stay.",
        );
    }
    blocked
}

fn damaged_file(
    report: &mut Report,
    label: &str,
    path: &Path,
    start: Option<&str>,
    check: impl FnOnce(&[u8]) -> crate::damage::Damage,
) -> bool {
    use crate::store::SourceRead;
    let detail = match crate::store::read_source(path) {
        SourceRead::Absent => None,
        SourceRead::Ready(bytes) => check(&bytes).detail(path, start),
        SourceRead::Invalid(why) | SourceRead::Unreadable(why) => Some(format!(
            "{}: cannot be read ({})",
            crate::damage::display_path(path),
            crate::event_text::display_cell(&why, 120)
        )),
    };
    if let Some(detail) = detail {
        report.push(Level::Fail, label, &detail);
        return true;
    }
    false
}

/// Republish one session's assets, or every session's.
fn refresh(
    root: &Path,
    target: &str,
    global: Option<&Path>,
    blocked: &[PathBuf],
    document: &mut Report,
) {
    let Some(core) = crate::shape::resolved_exe() else {
        document.push(
            Level::Fail,
            "refresh",
            "the core could not name its own binary",
        );
        return;
    };
    let mut found = discovered(root);
    found.sort_by(|left, right| left.0.cmp(&right.0));
    if target == "all" {
        if found.is_empty() {
            document.push(
                Level::Warn,
                "refresh",
                &format!(
                    "no existing sessions found in {}",
                    crate::inventory::Roots::under(root).sessions().display()
                ),
            );
            return;
        }
        for (name, dir) in found {
            if !blocked.contains(&dir) {
                refresh_one(&name, &dir, &core, global, document);
            }
        }
        return;
    }
    match found.into_iter().find(|(name, _)| name == target) {
        Some((_, dir)) if blocked.contains(&dir) => {}
        Some((name, dir)) => refresh_one(&name, &dir, &core, global, document),
        None => document.push(
            Level::Fail,
            &format!("refresh:{target}"),
            &format!("session '{target}' not found"),
        ),
    }
}

/// One session: rebind the core pin, republish the helper shims, re-render the
/// workspace manifest.
fn refresh_one(name: &str, dir: &Path, core: &Path, global: Option<&Path>, document: &mut Report) {
    let label = format!("refresh:{name}");
    let bytes = match crate::meta::read_bytes(dir) {
        Ok(bytes) => bytes,
        Err(why) => {
            document.push(
                Level::Fail,
                &label,
                &format!("could not read the session meta ({why})"),
            );
            return;
        }
    };
    let value = |key: &str| crate::lifecycle::meta_value(&bytes, key);
    let session = {
        let recorded = value("session");
        if recorded.is_empty() {
            name.to_owned()
        } else {
            recorded
        }
    };

    // Before the first write: an `ae refresh` relies on the helpers it found.
    let wait = crate::watchdog_lifecycle::BRIEF_LOCK_WAIT;
    let starts = match crate::watchdog_lifecycle::hold_starts(dir, wait) {
        Ok(starts) => starts,
        Err(why) => {
            document.push(
                Level::Fail,
                &label,
                &format!(
                    "an ae refresh or a watchdog start works on the session ({why}); retry when it is done"
                ),
            );
            return;
        }
    };

    // The pin is rebound to the binary DOING the refresh.
    for (key, new) in [
        ("ae_core", core.display().to_string()),
        ("ae_core_version", crate::shape::VERSION.to_owned()),
        ("ae_version", crate::shape::VERSION.to_owned()),
    ] {
        if let Err(why) = crate::meta::rewrite(dir, key, Some(&new)) {
            document.push(
                Level::Fail,
                &label,
                &format!("could not rebind {key} ({})", why.cause()),
            );
            return;
        }
    }

    if let Err(why) = crate::session_launch::assets::write_helpers(dir, core, &starts) {
        document.push(Level::Fail, &label, &why);
        return;
    }
    drop(starts);

    // The manifest reads the session's OWN recorded config and local overlay,
    // which is why a refresh renders the same document a launch does.
    let origin = or_dot(value("origin"));
    let work_dir = or_dot(value("work_dir"));
    let mut config_files: Vec<PathBuf> = Vec::new();
    let recorded = value("config");
    if !recorded.is_empty() {
        config_files.push(PathBuf::from(recorded));
    } else if let Some(global) = global {
        config_files.push(global.to_path_buf());
    }
    if let Some(local) = crate::config::local_overlay(dir, &origin) {
        config_files.push(local);
    }
    let mode = value("mode");
    let mode = if mode.is_empty() {
        "local".to_owned()
    } else {
        mode
    };
    let main_pane = value("main_pane");
    let main_pane = if main_pane.is_empty() {
        "%0".to_owned()
    } else {
        main_pane
    };
    let manifest = crate::render::manifest_document(
        dir,
        &session,
        &work_dir,
        &origin,
        &mode,
        &main_pane,
        &config_files,
    );
    if let Err(why) =
        crate::session_launch::assets::publish_document(&dir.join("workspace.md"), &manifest)
    {
        document.push(
            Level::Fail,
            &label,
            &format!("could not write the workspace manifest ({why})"),
        );
        return;
    }
    document.push(Level::Ok, &label, "refreshed session helpers and workspace");
}

/// A missing path fact renders as `.`.
fn or_dot(value: String) -> String {
    if value.is_empty() {
        ".".to_owned()
    } else {
        value
    }
}

/// `_check-deps` — the launch prelude's gate.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn check_deps(tail: &[String], err: &mut impl Write) -> crate::error::Result<u8> {
    if !tail.is_empty() {
        writeln!(err, "{CHECK_DEPS_USAGE}")?;
        return Ok(EXIT_USAGE);
    }
    if resolve_on_path("tmux").is_none() {
        writeln!(err, "{NO_TMUX}")?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

/// `_shims-render <session-dir>` — republish one session's helper set, bound to
/// the binary answering.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn shims_render(dir: &Path, tail: &[String], err: &mut impl Write) -> crate::error::Result<u8> {
    if let [extra, ..] = tail {
        writeln!(err, "ae: _shims-render: unexpected argument: {extra}")?;
        return Ok(EXIT_USAGE);
    }
    if !crate::lifecycle::dir_exists(dir) {
        writeln!(
            err,
            "ae: _shims-render: no session directory at {}",
            dir.display()
        )?;
        return Ok(EXIT_FAILED);
    }
    let Some(core) = crate::shape::resolved_exe() else {
        writeln!(err, "ae: the core could not name its own binary.")?;
        return Ok(EXIT_FAILED);
    };
    let wait = crate::watchdog_lifecycle::BRIEF_LOCK_WAIT;
    let written = crate::watchdog_lifecycle::hold_starts(dir, wait)
        .map_err(|why| format!("an ae refresh or a watchdog start works on the session ({why})"))
        .and_then(|starts| crate::session_launch::assets::write_helpers(dir, &core, &starts));
    match written {
        Ok(()) => Ok(0),
        Err(why) => {
            writeln!(err, "ae: {why}")?;
            Ok(EXIT_FAILED)
        }
    }
}

#[cfg(test)]
#[path = "doctor/leadfloor2_warnings_spec.rs"]
mod leadfloor2_warnings_spec;

#[cfg(test)]
#[path = "doctor/tmux38_menus_spec.rs"]
mod tmux38_menus_spec;

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests read back what the doors wrote; the boundary is on product code — see clippy.toml"
)]
mod tests {
    use super::*;

    pub(super) fn facts() -> Facts {
        Facts {
            version: "2026.9.1".to_owned(),
            core: Some(PathBuf::from("/opt/ae/versions/1/ae-core")),
            core_writable: Some(false),
            core_published: true,
            tmux: Some(PathBuf::from("/usr/bin/tmux")),
            tmux_floor: crate::tmux_floor::Probe::Executable("3.7b".to_owned()),
            boot: Some(1_789_105_855),
            git: Some(PathBuf::from("/usr/bin/git")),
            config: PathBuf::from("/home/me/.ae/config"),
            config_error: None,
            local_config: None,
            now: 1_789_200_000,
            quota: Vec::new(),
            main: Some("lead".to_owned()),
            workers: Some("colead".to_owned()),
            fleet_order: String::new(),
            fleet_order_error: None,
            profiles: vec![ProfileFacts {
                profile: "cl".to_owned(),
                command: "claude --dangerously-skip-permissions".to_owned(),
                executable: Some("claude".to_owned()),
                resolves: true,
                resolution_error: None,
            }],
            sessions_dir: PathBuf::from("/home/me/.ae/sessions"),
            worktrees_dir: PathBuf::from("/home/me/.ae/worktrees"),
            sessions: Vec::new(),
            seats: Vec::new(),
            damaged_records: Vec::new(),
            bindings: Vec::new(),
            reseat_cover: ReseatCover::Off,
            reseat_floor: ReseatFloor::Off,
        }
    }

    #[test]
    fn a_seat_is_covered_only_when_its_whole_tree_was_read() {
        use crate::procs::{Observed, Proc};
        use crate::tmux::ObservedPaneProbe;
        let probe = |pid| ObservedPaneProbe {
            command: "codex".to_owned(),
            pid,
        };
        let row = |pid, ppid, comm: &str| Proc {
            pid,
            ppid,
            comm: comm.to_owned(),
        };
        let table = [row(100, 1, "codex")];
        let unplaced = [row(100, 1, "codex"), row(900, 850, "claude")];
        assert_eq!(
            seat_reading(Some(&probe(Some(100))), Some(&table)),
            Observed::Harness(vec![crate::tool::ToolKind::Codex])
        );
        // A harness-named foreground over an UNREAD tree is not a check — nor
        // over a table missing the pane's root, or holding a harness ae cannot
        // place, which is exactly what a reseat's stop refuses on.
        for (probe, rows) in [
            (Some(probe(None)), Some(&table[..])),
            (Some(probe(Some(100))), None),
            (Some(probe(Some(100))), Some(&[][..])),
            (Some(probe(Some(100))), Some(&unplaced[..])),
            (None, Some(&table[..])),
        ] {
            assert_eq!(seat_reading(probe.as_ref(), rows), Observed::Unknown);
        }
    }

    /// A live seat with a recorded measurement gets one quiet `seat-version`
    /// row, with the release the fixtures prove beside it; a seat with none
    /// gets no row, because ae never asked and silence is not a reading.
    #[test]
    fn a_seat_that_measured_its_harness_gets_one_version_row_and_the_rest_none() {
        let seat = |agent: &str, version: Option<&str>| SeatFacts {
            session: "infra".to_owned(),
            agent: agent.to_owned(),
            pane: "%1".to_owned(),
            binary: "claude".to_owned(),
            profile: "p".to_owned(),
            observed: crate::procs::Observed::Unknown,
            version: version.map(|cell| (cell.to_owned(), false)),
        };
        let mut out = Report::default();
        seat_version_rows(&[], &mut out);
        assert!(out.rows().is_empty());
        seat_version_rows(
            &[
                seat("lead", Some("claude 2.1.330 (measured 2.1.330)")),
                seat("colead", None),
                seat(
                    "w1",
                    Some("codex-work unknown (unclassified) (measured: none)"),
                ),
            ],
            &mut out,
        );
        let rows: Vec<_> = out
            .rows()
            .iter()
            .map(|row| (row.level, row.label.as_str(), row.detail.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (
                    Level::Ok,
                    "seat-version",
                    "infra:lead claude 2.1.330 (measured 2.1.330)"
                ),
                (
                    Level::Ok,
                    "seat-version",
                    "infra:w1 codex-work unknown (unclassified) (measured: none)"
                ),
            ]
        );
    }

    #[test]
    fn a_seat_whose_pane_runs_another_harness_is_named_and_uncovered_ones_are_counted() {
        use crate::procs::Observed;
        use crate::tool::ToolKind;
        let seat = |agent: &str, binary: &str, observed| SeatFacts {
            session: "infra".to_owned(),
            agent: agent.to_owned(),
            pane: format!("%{}", agent.len()),
            binary: binary.to_owned(),
            profile: format!("p-{agent}"),
            observed,
            version: None,
        };
        let rows_of = |seats: &[SeatFacts]| {
            let mut out = Report::default();
            seat_identity_rows(seats, &mut out);
            out.rows
        };
        // NO LIVE SEAT, NO ROW: nothing was there to check.
        assert!(rows_of(&[]).is_empty());
        let rows = rows_of(&[
            seat("lead", "claude", Observed::Harness(vec![ToolKind::Claude])),
            // THE INCIDENT: records codex, the pane runs claude.
            seat("colead", "codex", Observed::Harness(vec![ToolKind::Claude])),
            // Recorded and foreign together is never clean.
            seat(
                "w1",
                "codex",
                Observed::Harness(vec![ToolKind::Claude, ToolKind::Codex]),
            ),
            seat("w2", "grok", Observed::Shell),
            seat("w3", "grok", Observed::Unrecognised("vim".to_owned())),
            seat("w4", "grok", Observed::Unknown),
        ]);
        let found = |needle: &str| {
            rows.iter()
                .find(|row| row.detail.contains(needle))
                .map(|row| (row.level, row.label.clone()))
        };
        assert_eq!(
            found(
                "infra:colead (pane %6) records codex (profile 'p-colead'); its pane runs claude"
            ),
            Some((Level::Warn, "seat-identity".to_owned())),
            "{rows:?}"
        );
        assert_eq!(
            found(
                "infra:w1 (pane %2) records codex (profile 'p-w1'); its pane runs claude and codex"
            ),
            Some((Level::Warn, "seat-identity".to_owned())),
            "{rows:?}"
        );
        assert!(
            !rows.iter().any(|row| row.detail.contains("infra:lead")),
            "a matching seat is counted, never listed: {rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.label == "seat-identity-hint"
                && row.level == Level::Warn
                && row.detail.contains("never rewrites")),
            "{rows:?}"
        );
        assert_eq!(
            found("3 of 6 live seat(s) checked"),
            Some((Level::Ok, "seat-identity".to_owned())),
            "{rows:?}"
        );
        assert!(
            found("uncovered: infra:w2 at a shell, infra:w3 runs 'vim', infra:w4 unreadable")
                .is_some(),
            "{rows:?}"
        );
        // All covered and all matching: one quiet line, no hint.
        let clean = rows_of(&[seat(
            "lead",
            "claude",
            Observed::Harness(vec![ToolKind::Claude]),
        )]);
        assert_eq!(clean.len(), 1, "{clean:?}");
        assert_eq!(clean[0].level, Level::Ok);
        assert_eq!(
            clean[0].detail,
            "1 of 1 live seat(s) checked; every checked seat runs the tool it records"
        );
    }

    #[test]
    fn the_columns_are_the_frozen_widths() {
        let row = Row {
            level: Level::Warn,
            label: "orphans".to_owned(),
            detail: "one".to_owned(),
        };
        assert_eq!(render_row(&row), "WARN  orphans        one\n");
    }

    #[test]
    fn a_clean_environment_reports_no_failure_and_exits_zero() {
        let document = report(&facts());
        assert_eq!(document.failures(), 0);
        assert_eq!(document.exit_code(), 0);
        let text = document.render();
        assert!(text.starts_with("ae doctor\n\n"), "{text}");
        assert!(
            text.contains("OK    ae             version 2026.9.1\n"),
            "{text}"
        );
        assert!(
            text.ends_with("Summary: 0 failure(s), 0 warning(s)\n"),
            "{text}"
        );
    }

    fn scope(name: &str, seen: Option<i64>) -> QuotaScopeFacts {
        QuotaScopeFacts {
            scope: name.to_owned(),
            seen,
        }
    }

    fn rows_labelled(facts: &Facts, label: &str) -> Vec<Row> {
        report(facts)
            .rows()
            .iter()
            .filter(|row| row.label == label)
            .cloned()
            .collect()
    }

    /// The bound is `QUOTA_READING_MAX_AGE_SECS`, inclusive: exactly at it is
    /// still a reading, one second past is not.
    #[test]
    fn a_quota_scope_is_named_only_when_its_reading_is_absent_or_past_the_bound() {
        let mut facts = facts();
        facts.quota = vec![
            scope("fresh", Some(facts.now - 60)),
            scope("at-bound", Some(facts.now - QUOTA_READING_MAX_AGE_SECS)),
            scope(
                "past-bound",
                Some(facts.now - QUOTA_READING_MAX_AGE_SECS - 1),
            ),
            scope("never", None),
            scope("future", Some(facts.now + 600)),
        ];
        let named: Vec<(String, Level)> = rows_labelled(&facts, "quota-feed")
            .into_iter()
            .map(|row| {
                (
                    row.detail.split(' ').next().unwrap_or_default().to_owned(),
                    row.level,
                )
            })
            .collect();
        assert_eq!(
            named,
            vec![
                ("past-bound".to_owned(), Level::Warn),
                ("never".to_owned(), Level::Warn)
            ]
        );
    }

    #[test]
    fn a_quota_feed_row_states_the_age_or_the_absence_and_the_fix_and_never_fails() {
        let mut facts = facts();
        facts.quota = vec![
            scope("work", Some(facts.now - 19 * 3_600)),
            scope("alt", None),
        ];
        let rows = rows_labelled(&facts, "quota-feed");
        assert!(
            rows[0]
                .detail
                .starts_with("work last quota reading is 19h old"),
            "{rows:?}"
        );
        assert!(
            rows[1].detail.starts_with("alt has no quota reading"),
            "{rows:?}"
        );
        for row in &rows {
            assert!(row.detail.contains("ae _quota-feed"), "{row:?}");
        }
        let document = report(&facts);
        assert_eq!((document.failures(), document.exit_code()), (0, 0));
    }

    #[test]
    fn a_config_beyond_the_global_one_is_one_row_with_its_path_and_none_is_no_row() {
        let mut facts = facts();
        assert!(rows_labelled(&facts, "local-config").is_empty());
        facts.local_config = Some(PathBuf::from("/work/repo/.ae/config"));
        let rows = rows_labelled(&facts, "local-config");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].level, Level::Warn);
        assert!(
            rows[0].detail.starts_with("/work/repo/.ae/config "),
            "{rows:?}"
        );
    }

    /// The floor row REPORTS, it never fails the report: an ae below the floor
    /// still lists, still says its version and still upgrades itself, and a
    /// FAIL here would make `ae doctor` exit non-zero on a sound install.
    #[test]
    fn the_tmux_floor_row_warns_below_the_floor_and_never_fails_the_report() {
        use crate::tmux_floor::Probe;

        let row_named = |input: &Facts| {
            report(input)
                .rows()
                .iter()
                .find(|row| row.label == "tmux-floor")
                .cloned()
                .unwrap_or_else(|| panic!("the report carries a tmux-floor row"))
        };

        let clean = row_named(&facts());
        assert_eq!(clean.level, Level::Ok);
        assert!(clean.detail.contains("3.7b"), "{}", clean.detail);
        assert!(clean.detail.contains("clears"), "{}", clean.detail);

        let mut old = facts();
        old.tmux_floor = Probe::Server("3.3a".to_owned());
        let below = row_named(&old);
        assert_eq!(below.level, Level::Warn);
        assert!(below.detail.contains("BELOW"), "{}", below.detail);
        assert!(
            below.detail.contains("brew install tmux"),
            "the row carries the fix: {}",
            below.detail
        );
        assert_eq!(
            report(&old).exit_code(),
            0,
            "a machine below the floor has a sound install"
        );

        let mut none = facts();
        none.tmux_floor = Probe::Silent;
        let missing = row_named(&none);
        assert_eq!(missing.level, Level::Warn);
        assert!(
            missing.detail.starts_with("tmux not found"),
            "{}",
            missing.detail
        );
    }

    #[test]
    fn a_missing_hard_dependency_fails_the_report() {
        let mut input = facts();
        input.tmux = None;
        let document = report(&input);
        assert_eq!(document.exit_code(), EXIT_FAILED);
        assert!(
            document
                .render()
                .contains("FAIL  tmux           tmux not found in PATH\n"),
            "{}",
            document.render()
        );
    }

    #[test]
    fn a_config_that_does_not_parse_is_one_failure_and_names_itself() {
        let mut input = facts();
        input.config_error = Some("Error: /c:3: invalid agent name".to_owned());
        let document = report(&input);
        assert!(
            document
                .rows()
                .iter()
                .any(|row| row.label == "config" && row.level == Level::Fail),
            "{:?}",
            document.rows()
        );
    }

    #[test]
    fn an_unresolvable_profile_names_the_command_it_could_not_find() {
        let mut input = facts();
        input.profiles[0].resolves = false;
        let document = report(&input);
        assert!(
            document.render().contains("command 'claude' not found"),
            "{}",
            document.render()
        );
    }

    #[test]
    fn a_client_resolution_failure_keeps_its_profile_and_reason() {
        let mut input = facts();
        input.profiles[0].resolution_error = Some("HOME unavailable".to_owned());
        let document = report(&input);
        assert!(
            document
                .render()
                .contains("FAIL  agent:cl       HOME unavailable"),
            "{}",
            document.render()
        );
    }

    #[test]
    fn a_command_with_no_executable_word_is_quoted_back() {
        let mut input = facts();
        input.profiles[0].executable = None;
        input.profiles[0].command = "FOO=bar".to_owned();
        assert!(
            report(&input)
                .render()
                .contains("could not determine executable from 'FOO=bar'"),
            "{}",
            report(&input).render()
        );
    }

    #[test]
    fn doctor_prints_no_reserved_guard_row_since_the_category_is_retired() {
        let text = report(&facts()).render();
        assert!(!text.contains("workspace.reserved"), "{text}");
        assert!(
            !text.to_ascii_lowercase().contains("reserved guard"),
            "{text}"
        );
    }

    /// PIN: a BROKEN `fleet_order` line is reported, not folded into "no order".
    /// The bar stays silent by design, so doctor is the only place that can say
    /// the key was LOST rather than never written.
    #[test]
    fn doctor_reports_a_fleet_order_line_it_could_not_read_at_all() {
        let mut input = facts();
        input.fleet_order_error = Some("fleet_order is malformed".to_owned());
        let text = report(&input).render();
        assert!(
            text.contains("WARN  workspace.fleet_order fleet_order is malformed\n"),
            "{text}"
        );
        assert!(
            !text.contains("no chosen order"),
            "a lost key must not read as a deliberate one: {text}"
        );
    }

    /// PIN: `ae doctor` is the ONE place a dropped `fleet_order` entry is named,
    /// and a session that is merely STOPPED is never one of them — ordering a
    /// fleet so it returns the same way across restarts is the point of the key.
    #[test]
    fn doctor_names_the_dropped_fleet_order_entries_but_never_a_stopped_session() {
        let recorded = |name: &str, live: bool| SessionFacts {
            name: name.to_owned(),
            live,
            server: crate::inventory::ServerId::Ambient,
            core_bin: "/c".to_owned(),
            core_usable: true,
            core_version: "2026.9.1".to_owned(),
            glue_version: "2026.9.1".to_owned(),
            last_live: crate::tmux::Evidence::Silent,
        };
        let mut input = facts();
        input.sessions = vec![recorded("aedev", true), recorded("infra", false)];
        // `aedve` is a legal session NAME and a typo all the same; `aedev`
        // repeats; `not a name` is illegal. `infra` is stopped and legitimate.
        // The grammar drops are named first, then the names ae has no record of.
        input.fleet_order = "aedev, infra, aedve, aedev, not a name".to_owned();
        let text = report(&input).render();
        assert!(
            text.contains("workspace.fleet_order aedev, infra — ignored: aedev, not a name, aedve"),
            "{text}"
        );
        // Clean order, clean row — and a stopped session still places.
        let mut input = facts();
        input.sessions = vec![recorded("aedev", true), recorded("infra", false)];
        input.fleet_order = "aedev, infra".to_owned();
        let document = report(&input);
        assert_eq!(document.failures(), 0);
        assert!(
            document
                .render()
                .contains("OK    workspace.fleet_order aedev, infra\n"),
            "{}",
            document.render()
        );
    }

    #[test]
    fn a_stopped_session_dir_is_an_orphan_warning_with_a_hint() {
        let mut input = facts();
        input.sessions.push(SessionFacts {
            name: "left".to_owned(),
            live: false,
            server: crate::inventory::ServerId::Ambient,
            core_bin: "/c".to_owned(),
            core_usable: true,
            core_version: "2026.9.1".to_owned(),
            glue_version: "2026.9.1".to_owned(),
            last_live: crate::tmux::Evidence::Silent,
        });
        let document = report(&input);
        assert_eq!(document.failures(), 0);
        let text = document.render();
        assert!(
            text.contains("1 session dir(s)/worktree(s) with no running session: left"),
            "{text}"
        );
        assert!(text.contains("orphans-hint"), "{text}");
    }

    #[test]
    fn a_session_with_no_usable_core_is_named_with_the_repair() {
        let mut input = facts();
        input.sessions.push(SessionFacts {
            name: "unbound".to_owned(),
            live: true,
            server: crate::inventory::ServerId::Ambient,
            core_bin: String::new(),
            core_usable: false,
            core_version: String::new(),
            glue_version: "2026.9.1".to_owned(),
            last_live: crate::tmux::Evidence::Silent,
        });
        let text = report(&input).render();
        assert!(text.contains("session unbound has no core bound"), "{text}");
        assert!(text.contains("repair with 'ae doctor --refresh'"), "{text}");
    }

    #[test]
    fn a_version_disagreement_between_this_core_and_a_session_pin_is_a_warning() {
        let mut input = facts();
        input.sessions.push(SessionFacts {
            name: "old".to_owned(),
            live: true,
            server: crate::inventory::ServerId::Ambient,
            core_bin: "/c".to_owned(),
            core_usable: true,
            core_version: "2026.8.4".to_owned(),
            glue_version: "2026.8.4".to_owned(),
            last_live: crate::tmux::Evidence::Silent,
        });
        let text = report(&input).render();
        assert!(
            text.contains(
                "this core is 2026.9.1; pinned elsewhere: old (core 2026.8.4, glue 2026.8.4)"
            ),
            "{text}"
        );
        assert_eq!(report(&input).failures(), 0, "drift is never a failure");
    }

    #[test]
    fn the_executable_word_skips_an_env_prefix() {
        assert_eq!(
            executable_of("env OPENCODE_CONFIG=/x opencode"),
            Some("opencode".to_owned())
        );
        assert_eq!(executable_of("claude -p"), Some("claude".to_owned()));
        assert_eq!(executable_of("FOO=bar"), None);
    }

    #[test]
    fn refresh_takes_an_optional_target_and_never_eats_a_flag() {
        let words = |list: &[&str]| list.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse(&words(&[])).unwrap().refresh, None);
        assert_eq!(
            parse(&words(&["--refresh"])).unwrap().refresh,
            Some("all".to_owned())
        );
        assert_eq!(
            parse(&words(&["--refresh", "aedev"])).unwrap().refresh,
            Some("aedev".to_owned())
        );
        let parsed = parse(&words(&["--refresh", "--global", "/g"])).unwrap();
        assert_eq!(parsed.refresh, Some("all".to_owned()));
        assert_eq!(parsed.global, Some(PathBuf::from("/g")));
        assert_eq!(parse(&words(&["--wat"])), Err("--wat".to_owned()));
        assert_eq!(parse(&words(&["--global"])), Err("--global".to_owned()));
    }

    #[test]
    fn an_absolute_program_is_taken_as_given_and_never_looked_up() {
        assert_eq!(resolve_on_path("/definitely/not/here"), None);
        assert_eq!(resolve_on_path(""), None);
    }

    #[test]
    fn check_deps_takes_no_arguments_at_all() {
        // `_check-deps` takes no flags at all.
        let mut err = Vec::new();
        let code = check_deps(&["--bash-major".to_owned(), "5".to_owned()], &mut err).unwrap();
        assert_eq!(code, EXIT_USAGE);
        assert!(
            String::from_utf8_lossy(&err).contains(CHECK_DEPS_USAGE),
            "{}",
            String::from_utf8_lossy(&err)
        );
    }

    #[test]
    fn a_writable_core_is_a_warning_and_a_read_only_one_is_not() {
        let mut writable = facts();
        writable.core_writable = Some(true);
        let checkout = Facts {
            core_published: false,
            ..writable.clone()
        };
        let row = report(&writable)
            .rows
            .into_iter()
            .find(|row| row.label == "core")
            .expect("a core row");
        assert_eq!(row.level, Level::Warn);
        assert!(row.detail.contains("writable"), "{}", row.detail);

        let row = report(&facts())
            .rows
            .into_iter()
            .find(|row| row.label == "core")
            .expect("a core row");
        assert_eq!(row.level, Level::Ok);

        // A checkout build is writable because `cargo build` writes it.
        let row = report(&checkout)
            .rows
            .into_iter()
            .find(|row| row.label == "core")
            .expect("a core row");
        assert_eq!(row.level, Level::Ok);
    }

    #[test]
    fn no_row_reports_on_an_interpreter_ae_no_longer_ships() {
        let document = report(&facts());
        assert!(
            !document.rows.iter().any(|row| row.label == "bash"),
            "ae ships no bash, so there is no bash row to fill"
        );
    }

    /// PIN (a): the verdict half of the input-map check — intact, one key
    /// missing, a key bound to a foreign command, a stale Up binding present.
    #[test]
    fn the_input_map_compare_names_what_broke_and_nothing_else() {
        use crate::session_tmux::ExpectedBinding;
        use crate::tmux::KeyBinding;
        let entry = |table: &str, key: &str, absent: bool, names_launcher: bool| ExpectedBinding {
            table: table.to_owned(),
            key: key.to_owned(),
            absent,
            names_launcher,
            exact_command: None,
        };
        let bound = |key: &str, command: &str| KeyBinding {
            key: key.to_owned(),
            command: command.to_owned(),
        };
        let expected = vec![
            entry("root", "MouseDown1Status", false, true),
            entry("root", "MouseUp1Status", true, false),
            entry("prefix", "a", false, true),
        ];
        let ae = "run-shell '/opt/ae' 'orchestrator'";
        let down = bound("MouseDown1Status", ae);
        let hotkey = bound("a", ae);
        let table = |root: Vec<KeyBinding>| {
            vec![
                ("root".to_owned(), root),
                ("prefix".to_owned(), vec![hotkey.clone()]),
            ]
        };
        assert!(compare_bindings(&expected, &table(vec![down.clone()]), "/opt/ae").is_empty());
        assert_eq!(
            compare_bindings(&expected, &table(Vec::new()), "/opt/ae"),
            vec!["missing root MouseDown1Status"]
        );
        assert_eq!(
            compare_bindings(
                &expected,
                &table(vec![bound("MouseDown1Status", "select-window -t {mouse}")]),
                "/opt/ae"
            ),
            vec!["root MouseDown1Status is bound to a foreign command"]
        );
        assert_eq!(
            compare_bindings(
                &expected,
                &table(vec![down, bound("MouseUp1Status", ae)]),
                "/opt/ae"
            ),
            vec!["stale root MouseUp1Status is still bound"]
        );
        // Presence-only: a launcher-less entry (the 3.4 Down pair) never reads
        // as foreign, whatever its command is.
        let legacy = vec![entry("root", "MouseDown1Status", false, false)];
        assert!(
            compare_bindings(
                &legacy,
                &table(vec![bound("MouseDown1Status", "select-window -t {mouse}")]),
                "/opt/ae"
            )
            .is_empty()
        );
    }

    /// PIN (a2): the owner's own argv round-trips clean on BOTH capabilities —
    /// the 3.4 Down pair carries no launcher and must not read as foreign —
    /// and a foreign command on a launcher-naming key still warns per row.
    #[test]
    fn the_owner_round_trips_clean_on_both_capabilities() {
        use crate::session_tmux::{expected_status_bindings, status_bindings_argv};
        use crate::tmux::KeyBinding;
        let server =
            crate::inventory::ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        let launcher = vec!["/opt/ae".to_owned()];
        let root = "root".to_owned();
        for menu_mouse in [true, false] {
            let mut tables: Vec<(String, Vec<KeyBinding>)> = vec![
                ("root".to_owned(), Vec::new()),
                ("prefix".to_owned(), Vec::new()),
                ("copy-mode".to_owned(), Vec::new()),
                ("copy-mode-vi".to_owned(), Vec::new()),
            ];
            for binding in status_bindings_argv(&server, &launcher, menu_mouse) {
                let words = binding.as_args();
                let Some(at) = words.iter().position(|word| word == "bind-key") else {
                    continue;
                };
                // `-n KEY` is tmux's spelling of `-T root KEY`.
                let (table, key, tail) = if words.get(at + 1).is_some_and(|flag| flag == "-n") {
                    (Some(&root), words.get(at + 2), at + 3)
                } else {
                    (words.get(at + 2), words.get(at + 3), at + 4)
                };
                let (Some(table), Some(key)) = (table, key) else {
                    continue;
                };
                tables
                    .iter_mut()
                    .find(|(name, _)| name == table)
                    .expect("the owner binds root, prefix and the two mode tables")
                    .1
                    .push(KeyBinding {
                        key: key.clone(),
                        command: words[tail..].join(" "),
                    });
            }
            let expected = expected_status_bindings(menu_mouse);
            assert!(
                compare_bindings(&expected, &tables, "/opt/ae").is_empty(),
                "menu_mouse={menu_mouse}"
            );
            let foreign_key = if menu_mouse {
                "MouseDown1Status"
            } else {
                "MouseUp1Status"
            };
            let mut dirty = tables.clone();
            dirty
                .iter_mut()
                .find(|(name, _)| name == "root")
                .expect("a root table")
                .1
                .iter_mut()
                .find(|listed| listed.key == foreign_key)
                .expect("the launcher-naming key")
                .command = "select-window -t {mouse}".to_owned();
            assert_eq!(
                compare_bindings(&expected, &dirty, "/opt/ae"),
                vec![format!("root {foreign_key} is bound to a foreign command")],
                "menu_mouse={menu_mouse}"
            );
        }
    }

    /// PIN: the check reads running recorded servers plus this invocation's
    /// launch target — stopped sessions, ambient records and an ambiguous
    /// target contribute nothing.
    #[test]
    fn the_bindings_check_reads_running_servers_and_the_launch_target() {
        use crate::inventory::ServerId;
        use crate::meta::Selector;
        let named = |name: &str| ServerId::Selected(Selector::Name(name.to_owned()));
        let recorded = |name: &str, live: bool, server: ServerId| SessionFacts {
            name: name.to_owned(),
            live,
            server,
            core_bin: "/c".to_owned(),
            core_usable: true,
            core_version: "2026.9.1".to_owned(),
            glue_version: "2026.9.1".to_owned(),
            last_live: crate::tmux::Evidence::Silent,
        };
        let sessions = vec![
            recorded("one", true, named("sock-a")),
            recorded("two", true, named("sock-a")),
            recorded("parked", false, named("sock-b")),
            recorded("loose", true, ServerId::Ambient),
        ];
        assert_eq!(
            bindings_servers(&sessions, Some(named("ae"))),
            vec![named("sock-a"), named("ae")]
        );
        assert_eq!(bindings_servers(&sessions, None), vec![named("sock-a")]);
        assert_eq!(
            bindings_servers(&sessions, Some(named("sock-a"))),
            vec![named("sock-a")]
        );
        assert!(bindings_servers(&[], None).is_empty());
    }

    /// PIN: an empty declared pair resolves to the ambient server. Nothing reads
    /// its hyperlink entry, so the check never judges it.
    #[test]
    fn the_bindings_check_takes_no_server_from_an_empty_declared_pair() {
        let empty = crate::doors::Declared {
            kind: String::new(),
            value: String::new(),
        };
        let target = crate::doors::launch_target(Some(&empty));
        let servers = bindings_servers(&[], target);
        assert!(servers.is_empty(), "judged without a read: {servers:?}");
    }

    /// PIN (bindshape, b): one row per server — two spellings tmux proves are
    /// one socket keep the first; unprovable equivalence keeps both rows.
    #[test]
    fn the_bindings_check_reports_one_server_once() {
        use crate::inventory::ServerId;
        use crate::meta::Selector;
        fn observed(server: &ServerId) -> Option<String> {
            match server {
                ServerId::Selected(Selector::Name(name)) if name == "elsewhere" => None,
                _ => Some("/private/tmp/tmux-501/ae".to_owned()),
            }
        }
        let named = ServerId::Selected(Selector::Name("ae".to_owned()));
        let socket = ServerId::Selected(Selector::Socket("/private/tmp/tmux-501/ae".into()));
        let elsewhere = ServerId::Selected(Selector::Name("elsewhere".to_owned()));
        let mut proven = crate::fleet_read::SocketPaths::asking(observed);
        assert_eq!(
            dedupe_servers(vec![named.clone(), socket.clone()], &mut proven),
            vec![named.clone()]
        );
        let mut proven = crate::fleet_read::SocketPaths::asking(observed);
        assert_eq!(
            dedupe_servers(vec![socket.clone(), named.clone()], &mut proven),
            vec![socket]
        );
        let mut unproven = crate::fleet_read::SocketPaths::asking(observed);
        assert_eq!(
            dedupe_servers(vec![named.clone(), elsewhere.clone()], &mut unproven),
            vec![named, elsewhere]
        );
    }

    /// PIN (bindshape, c): a key bound to another ae's launcher names that ae —
    /// only a command naming no ae at all reads as foreign.
    #[test]
    fn the_input_map_compare_names_another_ae_instead_of_crying_foreign() {
        use crate::session_tmux::ExpectedBinding;
        use crate::tmux::KeyBinding;
        let expected = vec![ExpectedBinding {
            table: "root".to_owned(),
            key: "MouseDown1Status".to_owned(),
            absent: false,
            names_launcher: true,
            exact_command: None,
        }];
        let listed = |command: &str| {
            vec![(
                "root".to_owned(),
                vec![KeyBinding {
                    key: "MouseDown1Status".to_owned(),
                    command: command.to_owned(),
                }],
            )]
        };
        // Another ae, checkout shape: not this ae's link, but an ae launcher.
        assert_eq!(
            compare_bindings(
                &expected,
                &listed(
                    "run-shell -b 'env' 'AE_HOME=/h/.ae' \
                     '/h/.ae/versions/2026.9.117/ae-core' 'orchestrator' '--popup'"
                ),
                "/h/.local/bin/ae"
            ),
            vec![
                "root MouseDown1Status is bound by another ae: \
                 /h/.ae/versions/2026.9.117/ae-core"
            ]
        );
        // This ae's own launcher stays intact.
        assert!(
            compare_bindings(
                &expected,
                &listed("run-shell -b '/h/.local/bin/ae' 'orchestrator' '--popup'"),
                "/h/.local/bin/ae"
            )
            .is_empty()
        );
        // No ae word at all stays foreign.
        assert_eq!(
            compare_bindings(
                &expected,
                &listed("select-window -t {mouse}"),
                "/h/.local/bin/ae"
            ),
            vec!["root MouseDown1Status is bound to a foreign command"]
        );
    }

    /// PIN (c): the `tmux.bindings` row text — intact, missing, foreign,
    /// unreadable, and no server at all.
    #[test]
    fn the_bindings_row_names_the_server_the_key_and_the_repair() {
        let row_named = |input: &Facts| {
            report(input)
                .rows()
                .iter()
                .find(|row| row.label == "tmux.bindings")
                .cloned()
                .unwrap_or_else(|| panic!("the report carries a tmux.bindings row"))
        };
        let quiet = row_named(&facts());
        assert_eq!(quiet.level, Level::Ok);
        assert!(
            quiet.detail.contains("nothing to check"),
            "{}",
            quiet.detail
        );

        let found = |status| BindingsFacts {
            server: "-L ae".to_owned(),
            version: "3.7b".to_owned(),
            status,
        };
        // (status, level, needle): every row names its server, and a broken
        // one names the key and the repair — Warn, never Fail.
        for (status, level, needle) in [
            (BindingsStatus::Intact, Level::Ok, "bound to this ae"),
            (
                BindingsStatus::Broken(vec!["missing root MouseDown1Status".to_owned()]),
                Level::Warn,
                "missing root MouseDown1Status",
            ),
            (
                BindingsStatus::Broken(vec!["prefix a is bound to a foreign command".to_owned()]),
                Level::Warn,
                "prefix a is bound to a foreign command",
            ),
            (
                BindingsStatus::Broken(vec!["stale root MouseUp1Status is still bound".to_owned()]),
                Level::Warn,
                "stale root MouseUp1Status is still bound",
            ),
            (
                BindingsStatus::Unreadable {
                    why: "tmux 3.3a is below the 3.4 floor ae launches on".to_owned(),
                },
                Level::Warn,
                "key bindings unreadable (tmux 3.3a",
            ),
        ] {
            let mut input = facts();
            input.bindings = vec![found(status)];
            let row = row_named(&input);
            assert_eq!(row.level, level, "{}", row.detail);
            assert!(row.detail.contains("-L ae"), "{}", row.detail);
            assert!(row.detail.contains(needle), "{}", row.detail);
            if level == Level::Warn && !needle.contains("unreadable") {
                assert!(row.detail.contains("reassert with"), "{}", row.detail);
            }
            assert_eq!(
                report(&input).failures(),
                0,
                "never a failure: {}",
                row.detail
            );
        }
        let mut input = facts();
        input.bindings = vec![found(BindingsStatus::Unreadable {
            why: "list-keys -T root did not answer".to_owned(),
        })];
        assert!(
            !row_named(&input).detail.contains("intact"),
            "never a false intact"
        );
    }

    fn cover_row(
        profile: &str,
        scope: crate::autoreseat::Scope,
        cover: crate::autoreseat::Cover,
        suggested: &[&str],
    ) -> crate::autoreseat::ProfileCover {
        crate::autoreseat::ProfileCover {
            profile: profile.to_owned(),
            scope,
            cover,
            suggested: suggested.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn account(
        tool: crate::tool::ToolKind,
        store: crate::autoreseat::Store,
    ) -> crate::autoreseat::Scope {
        crate::autoreseat::Scope::Account { tool, store }
    }

    fn home(path: &str) -> crate::autoreseat::Store {
        crate::autoreseat::Store::Proven(PathBuf::from(path))
    }

    fn cover_facts(rows: Vec<crate::autoreseat::ProfileCover>) -> Facts {
        let mut input = facts();
        input.reseat_cover = ReseatCover::Judged(rows);
        input
    }

    fn floor_facts(floor: crate::autoreseat::FloorSetting, notes: &[&str]) -> Facts {
        let mut input = facts();
        input.reseat_floor = ReseatFloor::Judged {
            floor,
            tiers: 2,
            notes: notes.iter().map(|note| (*note).to_owned()).collect(),
        };
        input
    }

    #[test]
    fn the_floor_row_reads_skipped_when_auto_reseat_is_off() {
        assert_eq!(
            rows_labelled(&facts(), "reseat-floor"),
            vec![Row {
                level: Level::Ok,
                label: "reseat-floor".to_owned(),
                detail: "skipped (auto_reseat off)".to_owned(),
            }]
        );
    }

    #[test]
    fn the_floor_row_says_the_floor_and_how_many_tier_rows_it_reads() {
        use crate::autoreseat::FloorSetting;
        let found = |floor| rows_labelled(&floor_facts(floor, &[]), "reseat-floor");
        assert_eq!(
            found(FloorSetting::None),
            vec![Row {
                level: Level::Ok,
                label: "reseat-floor".to_owned(),
                detail: "no lead floor set".to_owned(),
            }]
        );
        assert_eq!(
            found(FloorSetting::At(3)),
            vec![Row {
                level: Level::Ok,
                label: "reseat-floor".to_owned(),
                detail: "lead floor 3, 2 model tier row(s)".to_owned(),
            }]
        );
    }

    #[test]
    fn every_floor_problem_is_its_own_warn_row_and_replaces_the_ok_row() {
        use crate::autoreseat::FloorSetting;
        let found = rows_labelled(
            &floor_facts(
                FloorSetting::Unusable("auto_reseat_lead_floor = \"high\"".to_owned()),
                &[
                    "auto_reseat_lead_floor = \"high\" is not a whole number",
                    "[model_tiers] one = 1, two = 3 differ",
                ],
            ),
            "reseat-floor",
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found.iter().all(|row| row.level == Level::Warn),
            "{found:?}"
        );
    }

    #[test]
    fn the_cover_row_reads_skipped_when_auto_reseat_is_off() {
        let found = rows_labelled(&facts(), "reseat-cover");
        assert_eq!(
            found,
            vec![Row {
                level: Level::Ok,
                label: "reseat-cover".to_owned(),
                detail: "skipped (auto_reseat off)".to_owned(),
            }]
        );
    }

    #[test]
    fn a_switch_on_with_no_profile_is_one_vacuous_ok_row() {
        let found = rows_labelled(&cover_facts(Vec::new()), "reseat-cover");
        assert_eq!(
            found,
            vec![Row {
                level: Level::Ok,
                label: "reseat-cover".to_owned(),
                detail: "no profile to judge".to_owned(),
            }]
        );
    }

    #[test]
    fn a_fully_covered_fleet_is_one_ok_row() {
        use crate::autoreseat::Cover;
        use crate::tool::ToolKind;
        let scope = || account(ToolKind::Claude, home("/h/.claude"));
        let input = cover_facts(vec![
            cover_row("a", scope(), Cover::Exit("x".to_owned()), &[]),
            cover_row("b", scope(), Cover::Exit("x".to_owned()), &[]),
            cover_row("c", scope(), Cover::Exit("a".to_owned()), &[]),
        ]);
        assert_eq!(
            rows_labelled(&input, "reseat-cover"),
            vec![Row {
                level: Level::Ok,
                label: "reseat-cover".to_owned(),
                detail: "all 3 profile(s) have an exit off their own account".to_owned(),
            }]
        );
    }

    /// A row on a profile covers THAT profile: the scope's row loses the name
    /// and its count drops by one, while a neighbour on the same account stays.
    #[test]
    fn a_covered_profile_leaves_its_scope_row_and_the_count_drops_by_one() {
        use crate::autoreseat::{Cover, Store};
        use crate::tool::ToolKind;
        let muse = || account(ToolKind::Muse, Store::Shared);
        let before = cover_facts(vec![
            cover_row("a", muse(), Cover::Bare, &["sol"]),
            cover_row("b", muse(), Cover::Bare, &["sol"]),
        ]);
        let after = cover_facts(vec![
            cover_row("a", muse(), Cover::Exit("sol".to_owned()), &[]),
            cover_row("b", muse(), Cover::Bare, &["sol"]),
        ]);
        let details = |input: &Facts| -> Vec<String> {
            rows_labelled(input, "reseat-cover")
                .into_iter()
                .map(|row| row.detail)
                .collect()
        };
        assert_eq!(
            details(&before),
            [
                "muse · shared: 2 profile(s) have no exit off this account: a, b — add under [auto_reseat], e.g. a = sol"
            ]
        );
        assert_eq!(
            details(&after),
            [
                "muse · shared: 1 profile(s) have no exit off this account: b — add under [auto_reseat], e.g. b = sol"
            ],
            "a is covered by its own row; b, on the same account, is not"
        );
    }

    /// One WARN row per account and per kind of doubt, in the order the
    /// profiles first name them; every named profile listed; the add-line is
    /// the first name's, said as an example.
    #[test]
    fn uncovered_profiles_are_one_warn_row_per_account_and_kind() {
        use crate::autoreseat::{Cover, Doubt, Scope, Store};
        use crate::tool::ToolKind;
        let muse = || account(ToolKind::Muse, Store::Shared);
        let claude = || account(ToolKind::Claude, home("/h/.claude"));
        let input = cover_facts(vec![
            cover_row("a", muse(), Cover::Bare, &["sol", "opus"]),
            cover_row("fine", muse(), Cover::Exit("sol".to_owned()), &[]),
            cover_row("b", muse(), Cover::Bare, &["sol", "opus"]),
            cover_row("c", claude(), Cover::Bare, &["x"]),
            cover_row(
                "d",
                account(ToolKind::Claude, home("/h/.claude-two")),
                Cover::Bare,
                &[],
            ),
            cover_row("e", claude(), Cover::Unproven(Doubt::Candidate), &["y"]),
            cover_row(
                "f",
                account(ToolKind::Claude, Store::Unknown),
                Cover::Unproven(Doubt::Own),
                &["x"],
            ),
            cover_row("g", Scope::Unreadable, Cover::Unproven(Doubt::Own), &[]),
        ]);
        let found: Vec<(Level, String)> = rows_labelled(&input, "reseat-cover")
            .into_iter()
            .map(|row| (row.level, row.detail))
            .collect();
        assert_eq!(
            found,
            vec![
                (
                    Level::Warn,
                    "muse · shared: 2 profile(s) have no exit off this account: a, b — add under [auto_reseat], e.g. a = sol, opus".to_owned()
                ),
                (
                    Level::Warn,
                    "claude · /h/.claude: 1 profile(s) have no exit off this account: c — add under [auto_reseat], e.g. c = x".to_owned()
                ),
                (
                    Level::Warn,
                    "claude · /h/.claude-two: 1 profile(s) have no exit off this account: d — no profile in [profiles] runs on another account, add one first".to_owned()
                ),
                (
                    Level::Warn,
                    "claude · /h/.claude: 1 profile(s) cannot prove an exit off this account — a candidate's account is not provable: e — add under [auto_reseat], e.g. e = y".to_owned()
                ),
                (
                    Level::Warn,
                    "claude · account not provable: 1 profile(s) cannot prove an exit off this account — their own account is not provable: f — add under [auto_reseat], e.g. f = x".to_owned()
                ),
                (
                    Level::Warn,
                    "? · command not readable: 1 profile(s) cannot prove an exit off this account — their own account is not provable: g".to_owned()
                ),
            ],
            "a Bare and an Unproven profile of one account never share a row; two homes of one tool are two rows"
        );
        let document = report(&input);
        assert_eq!(document.failures(), 0, "a WARN never fails the report");
        assert_eq!(document.exit_code(), 0);
        assert_eq!(document.warnings(), 6, "{}", document.render());
    }

    /// An open zone episode is reported for the orchestrator session only, once,
    /// with its start and reason; a plain session with the same record gets no
    /// line, and nothing is read when no wake row applies.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes only its own temporary ae home"
    )]
    fn an_open_zone_episode_is_named_for_the_orchestrator_session_only() {
        let home =
            std::env::temp_dir().join(format!("ae-doctor-wake-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&home);
        let record = format!(
            "{{\"ts\":\"2026-12-07T10:00:00Z\",\"actor\":\"watchdog\",\"action\":\"{}\",\"summary\":\"zone gone\"}}\n",
            crate::watchdog::schedwake::ZONE_UNKNOWN_ACTION
        );
        for (name, role) in [("orch", "meta_agent=true\n"), ("plain", "")] {
            let dir = home.join("sessions").join(name);
            std::fs::create_dir_all(&dir).expect("temporary session directory");
            std::fs::write(
                dir.join(crate::store::META),
                format!("schema=2\nsession={name}\n{role}seat.main=lead\nagent_bin.main=claude\n"),
            )
            .expect("temporary meta");
            std::fs::write(dir.join(crate::store::EVENTS), &record).expect("temporary journal");
        }
        let global = home.join("config");
        std::fs::write(
            &global,
            "[orchestrator_wake]\nmorning = daily 07:20 | Run the brief.\n",
        )
        .expect("temporary global config");
        let mut document = Report::default();
        orchestrator_wake_rows(&home, &global, &mut document);
        let details: Vec<&str> = document
            .rows()
            .iter()
            .map(|row| row.detail.as_str())
            .collect();
        assert_eq!(
            details,
            ["session orch since 2026-12-07T10:00:00Z: zone gone"],
            "{}",
            document.render()
        );
        std::fs::write(&global, "[orchestrator_wake]\n").expect("temporary global config");
        let mut quiet = Report::default();
        orchestrator_wake_rows(&home, &global, &mut quiet);
        assert!(quiet.rows().is_empty(), "{}", quiet.render());
        let _ = std::fs::remove_dir_all(&home);
    }
}
