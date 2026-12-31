//! Launch arguments: the `_launch` argv grammar, the working-copy mode and the environment the launch reads,
//! and the seat plan a launch resolves from the identity config.

use super::{Path, PathBuf, ServerId, TEST_PRE_LOCK_MARKER};
use crate::config::{ConfigError, IdentityConfig, Seat, Violation, name_defect, stated_seats};

// ---------------------------------------------------------------------------
// argv
// ---------------------------------------------------------------------------

/// Which working copy a launch creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `--local`: work in the caller's own directory, copy nothing.
    Local,
    /// `--worktree`: a detached git worktree under the worktrees root.
    Git,
    /// `--copy`: a full recursive copy, untracked files included.
    Full,
}

impl Mode {
    /// The spelling the meta records — the `mode=` values.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Git => "git",
            Self::Full => "full",
        }
    }

    /// The mode a recorded value names, or `None` when it names none.
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "git" => Some(Self::Git),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    /// The mode a configured `[workspace] copy` names: the recorded spellings
    /// plus `worktree`, the documented one, for the git worktree mode.
    pub(super) fn parse_config(value: &str) -> Option<Self> {
        match value {
            "worktree" => Some(Self::Git),
            other => Self::parse(other),
        }
    }
}

/// What the user's own argv said.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The mode flag, when one was given.
    pub mode: Option<Mode>,
    /// The session name, when one was typed.
    pub name: Option<String>,
    /// `use <name>` — the main-seat override for this launch.
    pub main: Option<String>,
    /// Global recipe for a new session.
    pub setup: Option<String>,
    /// `--from <uuid>` — the archive this session explicitly continues.
    pub from: Option<String>,
    /// The FROZEN worker list, when a relaunch supplies one.
    pub workers: Option<String>,
    /// Per-agent profile replacements for this launch, in command-line order.
    pub seat_profiles: Vec<(String, String)>,
    /// `--dir <path>` — the explicit origin for this launch.
    pub dir: Option<String>,
    /// A public attach override. `None` keeps the preamble's default.
    pub attach: Option<bool>,
    /// `--tmux` — the tmux view, never the app. The entry reads it; `_launch`
    /// accepts it in the user argv and ignores it, so the launch is today's.
    pub tmux: bool,
    /// `--resume` — the caller means an EXISTING session: it never creates
    /// one, and it is the explicit intent that lets a session named like an
    /// ae command resume (`ae sessions` alone never does, #284).
    pub resume: bool,
    /// `--expect-uuid <uuid>`, canonical — the bound resume: it resumes only
    /// the stopped session whose record names exactly this uuid.
    pub expect_uuid: Option<String>,
    /// `-y` or `-y=<token>`, valid only beside `--solo`: the human has already
    /// answered the idle question of dropping the colead of a recorded lead
    /// pair. The bare word is `Some("")`. The token is the identity a client
    /// prompt named (session, colead launch, pane, server), and the drop
    /// refuses when any of them changed. Neither form covers an owed reply or
    /// replaces the client prompt that asks inside an ae session.
    pub yes: Option<String>,
}

/// The refusal of `--expect-uuid` beside any other launch flag.
const BOUND_RESUME_GRAMMAR: &str = "Error: --expect-uuid binds one detached resume: ae <name> --resume --no-attach --expect-uuid <uuid>, with no other flag.";

impl Plan {
    /// A one-word public launch can be a misplaced helper. An existing
    /// session keeps its short name even when it is stopped.
    pub(crate) fn helper_refusal(&self, sessions: &Path) -> Option<String> {
        let name = self.name.as_deref()?;
        if !is_helper(name) {
            return None;
        }
        let dir = sessions.join(name);
        if crate::lifecycle::aliases::target(&dir).is_none()
            && super::node_exists(&dir.join(crate::store::META))
        {
            return None;
        }
        Some(format!(
            "Error: '{name}' is a session helper, not a new session name. Run it as: ae @<session> {name}. \
             No session was created; to create one with this name: ae {name} --local"
        ))
    }

    /// Whether this plan is exactly the bound resume: a name, `--resume`,
    /// `--no-attach` and `--expect-uuid`, and no other choice.
    fn is_bound_shape(&self) -> bool {
        self.expect_uuid.is_some()
            && self.setup.is_none()
            && self.name.is_some()
            && self.resume
            && self.attach == Some(false)
            && self.mode.is_none()
            && self.main.is_none()
            && self.from.is_none()
            && self.workers.is_none()
            && self.seat_profiles.is_empty()
            && self.dir.is_none()
            && !self.tmux
            && self.yes.is_none()
    }

    /// Whether this plan is exactly `<name> --solo`, with the answer `-y` and
    /// the attach choice and no other launch option: the only shape a
    /// continuation of a client prompt can carry.
    pub(super) fn is_bare_solo(&self) -> bool {
        self.name.is_some()
            && self.workers.as_deref() == Some("")
            && self.mode.is_none()
            && self.main.is_none()
            && self.from.is_none()
            && self.seat_profiles.is_empty()
            && self.dir.is_none()
            && !self.tmux
            && !self.resume
            && self.expect_uuid.is_none()
            && self.setup.is_none()
    }
}

/// Whether `user` is EXACTLY `<name> --resume --no-attach --expect-uuid
/// <uuid>`, each word once, in any order, for a session other than the
/// orchestrator seat: the launch the entry admits for every caller, the seat
/// included. The seat's own name is judged on the parsed name, so no word
/// order reaches the seat's special launch through it.
#[must_use]
pub fn is_bound_resume(user: &[String]) -> bool {
    user.len() == 5
        && parse_plan(user).is_ok_and(|plan| {
            plan.is_bound_shape()
                && plan.name.as_deref() != Some(crate::orchestrator::ORCHESTRATOR_SESSION)
        })
}

/// The one owner-approved drop. It is never a launch, even for a missing record.
pub(crate) fn bound_solo(user: &[String]) -> Option<(&str, String, &str)> {
    let [name, solo, expect, raw, owner, input] = user else {
        return None;
    };
    let uuid = crate::archive::canonical_uuid(raw);
    (crate::config::is_session_name(name)
        && solo == "--solo"
        && expect == "--expect-uuid"
        && !uuid.is_empty()
        && owner == "--owner-input"
        && crate::tracked::is_request_id(input)
        && input.starts_with(crate::tracked::Kind::Ask.id_prefix()))
    .then_some((name, uuid, input))
}

/// Parse the user's launch argv.
///
/// # Errors
///
/// The refusal line, ready for stderr.
pub fn parse_plan(args: &[String]) -> Result<Plan, String> {
    parse_plan_with_attach(args, false)
}

/// Parse the same grammar for the orchestrator seat, whose existing public
/// surface also permits an explicit `--attach`.
pub(crate) fn parse_plan_with_attach(args: &[String], allow_attach: bool) -> Result<Plan, String> {
    PlanParser {
        plan: Plan::default(),
        rest: args,
        allow_attach,
        colead_override: false,
        one_mode: false,
    }
    .parse()
}

/// The refusal of a second working-copy mode flag in the seat's launch.
const SEAT_ONE_MODE: &str = "Error: more than one of --local, --copy and --worktree.";

/// [`parse_plan`] for the orchestrator seat's launch: the same grammar, and a
/// second working-copy mode flag in the option position is refused rather than
/// replacing the first, because the seat's create names exactly one. A value
/// such as a `--dir` path is consumed verbatim and counts as no flag.
pub(crate) fn parse_seat_plan(args: &[String]) -> Result<Plan, String> {
    PlanParser {
        plan: Plan::default(),
        rest: args,
        allow_attach: false,
        colead_override: false,
        one_mode: true,
    }
    .parse()
}

/// The launch grammar's cursor and accumulated decisions. Values are consumed
/// verbatim; only a word in the option position is interpreted as a flag.
struct PlanParser<'a> {
    plan: Plan,
    rest: &'a [String],
    allow_attach: bool,
    colead_override: bool,
    /// The seat's policy: a second mode flag is refused, not taken.
    one_mode: bool,
}

impl PlanParser<'_> {
    fn parse(mut self) -> Result<Plan, String> {
        while let [word, tail @ ..] = self.rest {
            self.rest = tail;
            self.parse_word(word)?;
        }
        if self.colead_override && self.plan.workers.as_deref() == Some("") {
            return Err(
                "Error: '--solo' starts the lead alone; drop --colead/--seat <worker>.".to_owned(),
            );
        }
        if self.plan.expect_uuid.is_some() && !self.plan.is_bound_shape() {
            return Err(BOUND_RESUME_GRAMMAR.to_owned());
        }
        if self.plan.yes.is_some() && self.plan.workers.as_deref() != Some("") {
            return Err(
                "Error: '-y' belongs to '--solo': ae <name> --solo -y drops the colead of a recorded pair without the idle question.".to_owned(),
            );
        }
        if self.plan.setup.is_some() {
            if self.plan.resume || self.plan.from.is_some() || self.plan.main.is_some() {
                return Err("Error: --setup conflicts with --resume, --from and 'use'.".into());
            }
            for (agent, _) in &self.plan.seat_profiles {
                if agent != "lead" && agent != "colead" {
                    return Err(format!("Error: --setup has no seat {agent}"));
                }
                if agent == "colead" && self.plan.workers.is_some() {
                    return Err("Error: --solo conflicts with colead".into());
                }
            }
        }
        Ok(self.plan)
    }

    fn parse_word(&mut self, word: &str) -> Result<(), String> {
        match word {
            "--worktree" | "--copy" | "--local" if self.one_mode && self.plan.mode.is_some() => {
                return Err(SEAT_ONE_MODE.to_owned());
            }
            "--worktree" => self.plan.mode = Some(Mode::Git),
            "--copy" => self.plan.mode = Some(Mode::Full),
            "--local" => self.plan.mode = Some(Mode::Local),
            "--attach" if self.allow_attach => self.plan.attach = Some(true),
            "--no-attach" => self.plan.attach = Some(false),
            "--tmux" if !self.allow_attach => self.plan.tmux = true,
            "--resume" if !self.allow_attach => self.plan.resume = true,
            "--solo" if !self.allow_attach => self.plan.workers = Some(String::new()),
            _ if !self.allow_attach && (word == "-y" || word.starts_with("-y=")) => {
                self.yes(word.strip_prefix("-y="))?;
            }
            _ if word == "--dir" || word.starts_with("--dir=") => {
                self.directory(word.strip_prefix("--dir="))?;
            }
            _ if word == "--setup" || word.starts_with("--setup=") => {
                let key = self.value(word.strip_prefix("--setup="));
                if !crate::config::is_config_key(&key) || self.plan.setup.replace(key).is_some() {
                    return Err("Error: give --setup once with a valid name".into());
                }
            }
            "use" => {
                let Some((value, tail)) = self.rest.split_first() else {
                    return Err("Error: 'use' requires an agent NAME bound in [roster] (e.g. ae myproject use colead)".to_owned());
                };
                self.plan.main = Some(value.clone());
                self.rest = tail;
            }
            _ if !self.allow_attach
                && (word == "--lead"
                    || word.starts_with("--lead=")
                    || word == "--colead"
                    || word.starts_with("--colead=")
                    || word == "--seat"
                    || word.starts_with("--seat=")) =>
            {
                self.seat_profile(word)?;
            }
            _ if word == "--from" || word.starts_with("--from=") => {
                self.archive(word.strip_prefix("--from="))?;
            }
            "--expect-uuid" if !self.allow_attach => self.expect_uuid()?,
            _ if word.starts_with("--") => {
                return Err(format!(
                    "Error: unknown flag '{word}'. Use --worktree, --copy, --local, --dir <path>, --no-attach, --tmux, --resume, --solo, --setup <name>, --from <archive-uuid>, --seat <agent>=<profile>, --lead <profile>, or --colead <profile>."
                ));
            }
            // A launch takes exactly one session name: a second positional is
            // a usage error, never a rename of the first.
            _ => {
                if let Some(first) = self.plan.name.as_deref() {
                    return Err(second_positional_refusal(first, word));
                }
                self.plan.name = Some(word.to_owned());
            }
        }
        Ok(())
    }

    /// `-y` or `-y=<token>`: once, and a token only in the spelling one argv
    /// word of a continuation can carry.
    fn yes(&mut self, token: Option<&str>) -> Result<(), String> {
        if self.plan.yes.is_some() {
            return Err("Error: '-y' is given once.".to_owned());
        }
        if let Some(token) = token
            && (token.is_empty()
                || !token
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '-')))
        {
            return Err("Error: '-y=<token>' takes letters, digits and . _ : - only.".to_owned());
        }
        self.plan.yes = Some(token.unwrap_or_default().to_owned());
        Ok(())
    }

    /// Inline values never advance the cursor. A missing split value is empty;
    /// each flag owns the validation and the order of its duplicate check.
    fn value(&mut self, inline: Option<&str>) -> String {
        if let Some(value) = inline {
            return value.to_owned();
        }
        match self.rest.split_first() {
            Some((value, tail)) => {
                self.rest = tail;
                value.clone()
            }
            None => String::new(),
        }
    }

    fn directory(&mut self, inline: Option<&str>) -> Result<(), String> {
        if self.plan.dir.is_some() {
            return Err(
                "Error: --dir may be given only once — a launch has one origin.".to_owned(),
            );
        }
        let value = self.value(inline);
        if value.is_empty() {
            return Err("Error: --dir requires a path.".to_owned());
        }
        self.plan.dir = Some(value);
        Ok(())
    }

    fn expect_uuid(&mut self) -> Result<(), String> {
        if self.plan.expect_uuid.is_some() {
            return Err("Error: --expect-uuid may be given only once.".to_owned());
        }
        let value = self.value(None);
        if value.is_empty() {
            return Err("Error: --expect-uuid requires a session uuid.".to_owned());
        }
        let uuid = crate::archive::canonical_uuid(&value);
        if uuid.is_empty() {
            return Err(format!(
                "Error: --expect-uuid '{value}' is not a session uuid."
            ));
        }
        self.plan.expect_uuid = Some(uuid);
        Ok(())
    }

    fn archive(&mut self, inline: Option<&str>) -> Result<(), String> {
        if self.plan.from.is_some() {
            return Err("Error: --from may be given only once — a session inherits from exactly one archive.".to_owned());
        }
        let value = self.value(inline);
        if value.is_empty() {
            return Err(
                "Error: --from requires an archive UUID (list them: ls ~/.ae/archive).".to_owned(),
            );
        }
        self.plan.from = Some(value);
        Ok(())
    }

    fn seat_profile(&mut self, word: &str) -> Result<(), String> {
        if word == "--seat" || word.starts_with("--seat=") {
            let raw = self.value(word.strip_prefix("--seat="));
            let Some((agent, profile)) = raw.split_once('=') else {
                return Err(
                    "Error: --seat requires <agent>=<profile> (e.g. --seat lead=sol62h)."
                        .to_owned(),
                );
            };
            if agent.is_empty() || profile.is_empty() {
                return Err("Error: --seat requires non-empty <agent>=<profile>.".to_owned());
            }
            return self.add_profile(agent, profile.to_owned());
        }
        let (agent, inline) = if word == "--lead" || word.starts_with("--lead=") {
            ("lead", word.strip_prefix("--lead="))
        } else {
            // Only the --colead sugar sets this parse-time solo conflict.
            self.colead_override = true;
            ("colead", word.strip_prefix("--colead="))
        };
        let profile = self.value(inline);
        if profile.is_empty() {
            return Err(format!("Error: --{agent} requires a profile."));
        }
        self.add_profile(agent, profile)
    }

    fn add_profile(&mut self, agent: &str, profile: String) -> Result<(), String> {
        if self
            .plan
            .seat_profiles
            .iter()
            .any(|(seen, _)| seen == agent)
        {
            return Err(format!(
                "Error: profile override for agent '{agent}' may be given only once."
            ));
        }
        self.plan.seat_profiles.push((agent.to_owned(), profile));
        Ok(())
    }
}

fn is_helper(word: &str) -> bool {
    crate::shim::lookup(word).is_some()
}

/// The refusal for a launch argv naming two sessions: it names both words,
/// and when one of them is a session helper it says how a helper is called —
/// a mistyped helper call must fail closed, not open a session named after
/// the last word.
fn second_positional_refusal(first: &str, second: &str) -> String {
    let helper = [first, second].into_iter().find(|word| is_helper(word));
    match helper {
        Some(helper) => format!(
            "Error: a launch takes exactly one session name, not two ('{first}' and '{second}'). \
             '{helper}' is a session helper — run it by its full path \
             (<state-root>/sessions/<session>/{helper} …) or as 'ae @<session> {helper} …'."
        ),
        None => format!(
            "Error: a launch takes exactly one session name, not two ('{first}' and '{second}')."
        ),
    }
}

/// Who asked for a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Starter {
    /// The caller the entry observed: a typed launch, a menu, a seat.
    #[default]
    Caller,
    /// The orchestrator autostart's own launch of the seat. It always holds
    /// the lifecycle lock, re-reads the record under it, and leaves a live
    /// seat alone: it never adopts, restamps or prints an attach hint.
    Autostart,
}

/// The facts the glue hands in — everything the core would otherwise have to
/// read out of the environment, which the capability boundary denies it.
#[derive(Debug, Clone)]
pub struct Env {
    /// `AE_HOME`.
    pub home: PathBuf,
    /// The caller's working directory.
    pub cwd: PathBuf,
    /// The global config file, when one is selected.
    pub global: Option<PathBuf>,
    /// The origin-local `.ae/config`, when one is selected.
    pub local: Option<PathBuf>,
    /// `socket`, `name`, `ambiguous` or empty — the recorded server's kind.
    pub server_kind: String,
    /// The recorded server's value.
    pub server_value: String,
    /// The server whose tmux client invoked ae, when the caller is in tmux.
    pub caller_server: Option<ServerId>,
    /// Whether the caller is inside tmux, which decides attach vs switch.
    pub inside_tmux: bool,
    /// Whether to attach when the session is up.
    pub attach: bool,
    /// The core the glue RESOLVED (`_ae_core_bind`), recorded as `ae_core` with
    /// the version it reported — the pin every helper re-resolves from meta.
    pub core: Option<PathBuf>,
    /// The version the resolved core reported, when the caller measured it.
    pub core_version: Option<String>,
    /// `--no-autostart`: start no companion — neither the watchdog nor the
    /// Telegram bridge.
    pub no_autostart: bool,
    /// Who asked for this launch: [`Starter::Autostart`] is the orchestrator
    /// autostart's own launch of the seat (`--autostart`).
    pub starter: Starter,
    /// Internal debug-build test seam: publish [`TEST_PRE_LOCK_MARKER`] after
    /// preflight and immediately before waiting for the lifecycle lock.
    pub(super) test_pre_lock_marker: Option<PathBuf>,
}

impl Env {
    /// The sessions root.
    pub(super) fn sessions(&self) -> PathBuf {
        self.home.join("sessions")
    }

    /// The managed working-copy root.
    pub(super) fn worktrees(&self) -> PathBuf {
        self.home.join("worktrees")
    }

    /// The server every tmux call in this launch addresses.
    pub(super) fn server(&self) -> ServerId {
        ServerId::from_typed_flags(&self.server_kind, &self.server_value)
            .unwrap_or(ServerId::Ambient)
    }

    /// The config files, in overlay order, for the document renders.
    pub(super) fn config_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        if let Some(global) = &self.global {
            files.push(global.clone());
        }
        if let Some(local) = &self.local {
            files.push(local.clone());
        }
        files
    }
}

/// Why a preamble could not be read.
pub(super) enum EnvError {
    /// A flag ae has no arm for, or one missing its value.
    OffendingWord(String),
    /// A well-formed pair ae will not act on, already phrased for the operator.
    Refused(String),
}

/// Read the preamble flags, then the user's own argv after `--`.
///
/// # Errors
///
/// The offending word, or the refusal.
pub(super) fn read_env(tail: &[String]) -> Result<(Env, Vec<String>), EnvError> {
    let mut env = Env {
        home: PathBuf::new(),
        cwd: PathBuf::new(),
        global: None,
        local: None,
        server_kind: String::new(),
        server_value: String::new(),
        caller_server: None,
        inside_tmux: false,
        attach: true,
        no_autostart: false,
        starter: Starter::Caller,
        test_pre_lock_marker: None,
        core: None,
        core_version: None,
    };
    let mut rest = tail;
    while let [flag, after @ ..] = rest {
        match flag.as_str() {
            "--" => {
                rest = after;
                break;
            }
            "--attach" => {
                env.attach = true;
                rest = after;
                continue;
            }
            "--no-attach" => {
                env.attach = false;
                rest = after;
                continue;
            }
            "--inside-tmux" => {
                env.inside_tmux = true;
                rest = after;
                continue;
            }
            "--no-autostart" => {
                env.no_autostart = true;
                rest = after;
                continue;
            }
            "--autostart" => {
                env.starter = Starter::Autostart;
                rest = after;
                continue;
            }
            "--test-pre-lock-marker" if cfg!(debug_assertions) => {
                env.test_pre_lock_marker = Some(TEST_PRE_LOCK_MARKER.into());
                rest = after;
                continue;
            }
            _ => {}
        }
        let Some((value, after)) = after.split_first() else {
            return Err(EnvError::OffendingWord(flag.clone()));
        };
        match flag.as_str() {
            "--home" => env.home = value.into(),
            "--cwd" => env.cwd = value.into(),
            "--global" => env.global = Some(value.into()),
            "--local-config" => env.local = Some(value.into()),
            "--server-kind" => env.server_kind.clone_from(value),
            "--server" => env.server_value.clone_from(value),
            "--caller-socket" => {
                env.caller_server =
                    Some(ServerId::from_typed_flags("socket", value).map_err(EnvError::Refused)?);
            }
            "--core" => env.core = Some(value.into()),
            "--core-version" => env.core_version = Some(value.clone()),
            _ => return Err(EnvError::OffendingWord(flag.clone())),
        }
        rest = after;
    }
    if env.home.as_os_str().is_empty() || env.cwd.as_os_str().is_empty() {
        return Err(EnvError::OffendingWord(
            "--home and --cwd are required".to_owned(),
        ));
    }
    // BEFORE ANY EFFECT, and it is the reason this lives in the parse: a kind
    // ae cannot type must NOT fall through to the ambient server: the launch
    // would build the session THERE and record the unusable pair in meta.
    if let Err(why) = ServerId::from_typed_flags(&env.server_kind, &env.server_value) {
        // The refusal says what could not be used; this line says what to do:
        // the pair arrives from the glue's AE_TMUX_SERVER* re-export, so the
        // human fixes it in the environment, not on this command line.
        return Err(EnvError::Refused(format!(
            "{why}\n  Set AE_TMUX_SERVER_KIND=name|socket with AE_TMUX_SERVER a server name or an absolute socket path, or launch from outside tmux."
        )));
    }
    Ok((env, rest.to_vec()))
}

// ---------------------------------------------------------------------------
// seat plan
// ---------------------------------------------------------------------------

/// The seats a launch will create, main first, workers in config order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    /// `seats[0]` is the main seat.
    pub seats: Vec<Seat>,
}

/// One named seat → its [`Seat`], or `Ok(None)` when the seat's profile is
/// undefined (its [`Violation::ProfileMissing`] is raised by the independent
/// roster pass in [`launch_plan`], so this returns no seat and no duplicate).
fn resolve_seat(
    cfg: &IdentityConfig,
    seat: &str,
    name: &str,
    slot: String,
    home: Option<&Path>,
) -> Result<Option<Seat>, Violation> {
    let Some(profile) = cfg.roster_profile(name) else {
        return Err(Violation::NotInRoster {
            seat: seat.to_owned(),
            name: name.to_owned(),
        });
    };
    let command = cfg.command(profile, home).map_err(|error| {
        let why = match error {
            ConfigError::ClientHome { client, reason, .. } => {
                format!("client '{client}': {reason}")
            }
            other => other.to_string(),
        };
        Violation::CommandResolution {
            name: name.to_owned(),
            profile: profile.to_owned(),
            why,
        }
    })?;
    let Some(command) = command else {
        // Undefined profile: reported once by the independent roster pass.
        return Ok(None);
    };
    let parsed = crate::launch_cmd::lex_simple_command(command.as_str()).map_err(|why| {
        Violation::CommandRefused {
            name: name.to_owned(),
            profile: profile.to_owned(),
            why,
        }
    })?;
    let tool = parsed.tool();
    // The `[fast]` row rides along unjudged: a resume validates its saved
    // roster through here and never reads `[fast]`, so only a fresh launch
    // judges it (`preflight::check_fast_rows`).
    let tier = cfg.fast(name);
    Ok(Some(Seat {
        slot,
        name: name.to_owned(),
        profile: profile.to_owned(),
        client_override: None,
        store_proven: false,
        command,
        assign_span: parsed.assign_span,
        argv_span: parsed.argv_span,
        binary: parsed.binary,
        tool,
        tier,
    }))
}

/// Resolve the workspace seats into a [`LaunchPlan`], validating both
/// directions: every seat name is in the grammar, bound once in `[roster]`,
/// bound to a defined and lexable profile, and named for one seat only; and
/// every `[roster]` row names a defined profile (a row bound to no seat is
/// legal — it is what `use <name>` selects).
///
/// # Errors
///
/// Every [`Violation`] found, in the order the config states things — never
/// just the first.
pub fn launch_plan(
    cfg: &IdentityConfig,
    main_override: Option<&str>,
    home: Option<&Path>,
) -> Result<LaunchPlan, Vec<Violation>> {
    let main_seat = if main_override.is_some() {
        "use"
    } else {
        "workspace.main"
    };
    let (named, mut violations) = stated_seats(
        main_seat,
        main_override
            .map(str::trim)
            .or(cfg.main.as_deref().map(str::trim)),
        cfg.workers.as_deref(),
    );
    // Validate EVERY roster profile binding independently, in config order,
    // BEFORE resolving seats — so an unseated row with a missing profile is still
    // reported (colead IMPORTANT-4), and a seat's profile is reported exactly once.
    for (name, profile) in &cfg.roster {
        if cfg.profile(profile).is_none() {
            violations.push(Violation::ProfileMissing {
                name: name.clone(),
                profile: profile.clone(),
            });
        }
    }
    let mut seats = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut worker_index = 0usize;
    for (seat, name) in &named {
        if let Some(violation) = name_defect(seat, name, &seen) {
            violations.push(violation);
            continue;
        }
        seen.push(name);
        let slot = if seat == "workspace.workers" {
            format!("worker.{worker_index}")
        } else {
            "main".to_owned()
        };
        match resolve_seat(cfg, seat, name, slot, home) {
            // A resolved seat consumes its worker index; a profile-missing seat
            // (Ok(None), already reported above) does not create a worker.
            Ok(Some(resolved)) => {
                if seat == "workspace.workers" {
                    worker_index += 1;
                }
                seats.push(resolved);
            }
            Ok(None) => {}
            Err(violation) => violations.push(violation),
        }
    }
    // A roster row bound to no seat is NOT a violation (ruled 2026-09-02, reversing
    // the v5 "dormant refuses" ruling): `[roster]` is the set of named agents this
    // workspace MAY launch, main/workers pick the defaults, and `use <name>` picks
    // another — which is only possible if an unseated row is legal. Its profile is
    // still validated above, so a typo in the binding is still caught.
    if violations.is_empty() {
        Ok(LaunchPlan { seats })
    } else {
        Err(violations)
    }
}

#[cfg(test)]
mod launch_plan_spec;

#[cfg(test)]
mod tests {
    use super::{Mode, SEAT_ONE_MODE, parse_plan, parse_seat_plan};

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    /// The seat's policy refuses a second mode flag in the option position
    /// only: a `--dir` value spelled like a flag is a path, and the ordinary
    /// grammar still takes the last flag.
    #[test]
    fn only_the_seat_parse_refuses_a_second_mode_flag_and_a_dir_value_is_no_flag() {
        for pair in [
            ["--local", "--copy"],
            ["--copy", "--worktree"],
            ["--worktree", "--local"],
            ["--local", "--local"],
        ] {
            let line = words(&["api", "--dir", "/w", pair[0], pair[1], "--no-attach"]);
            assert_eq!(
                parse_seat_plan(&line),
                Err(SEAT_ONE_MODE.to_owned()),
                "{pair:?}"
            );
            assert!(parse_plan(&line).is_ok(), "{pair:?}");
        }
        for value in ["--copy", "--local", "--worktree"] {
            let line = words(&["api", "--dir", value, "--worktree", "--no-attach"]);
            let plan = parse_seat_plan(&line).expect("a path spelled like a flag");
            assert_eq!(plan.dir.as_deref(), Some(value));
            assert_eq!(plan.mode, Some(Mode::Git));
        }
    }

    /// `-y` is the bare answer and `-y=<token>` the continuation of a client
    /// prompt. Both belong to `--solo`, each is given once, a token is one
    /// word of letters, digits and `. _ : -`, and neither is a bound resume.
    #[test]
    fn the_answer_word_takes_a_bare_or_one_token_form_beside_solo_only() {
        let bare = parse_plan(&words(&["pairs", "--solo", "-y", "--no-attach"])).expect("bare");
        assert_eq!(bare.yes.as_deref(), Some(""));
        assert!(bare.is_bare_solo());
        let token = "0199c0de-1111-4111-8111-111111111111:tok-co:12:0a1b2c3d4e5f6071";
        let line = words(&["pairs", "--solo", &format!("-y={token}"), "--no-attach"]);
        let bound = parse_plan(&line).expect("token");
        assert_eq!(bound.yes.as_deref(), Some(token));
        assert!(bound.is_bare_solo());
        assert!(!bound.is_bound_shape(), "a drop is no bound resume");
        for refused in [
            words(&["pairs", "--solo", "-y", "-y"]),
            words(&["pairs", "--solo", "-y=a", "-y=b"]),
            words(&["pairs", "--solo", "-y="]),
            words(&["pairs", "--solo", "-y=a b"]),
            words(&["pairs", "--solo", "-y=a/b"]),
            words(&["pairs", "-y=tok"]),
            words(&["pairs", "-y"]),
        ] {
            assert!(parse_plan(&refused).is_err(), "{refused:?}");
        }
        let with_dir = parse_plan(&words(&["pairs", "--solo", "-y", "--dir", "/w"])).expect("dir");
        assert!(!with_dir.is_bare_solo(), "--dir is another launch option");
    }
}
