//! The read-only settings overlay's bodies: quota rows, the resolved
//! `[workspace]` table and the about facts. The loader reads through the
//! existing owners on its thread; this module resolves and carries, and
//! [`super::draw`] renders. Nothing here reads the world except through
//! `config`'s readers, and only when the loader calls it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::render::{Audience, GenericRule};
use crate::stats_store::disk::{Glance, Progress, Refused, ThisProgress};

/// Where one config row's value came from, most specific first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigSource {
    /// Pinned in the home session's meta at launch.
    Launch,
    /// The session's origin local overlay.
    Session,
    /// The global file the meta names, else the current global.
    Global,
    /// The owning reader's default.
    Default,
}

impl ConfigSource {
    /// The word the row prints in its provenance column.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Session => "session",
            Self::Global => "global",
            Self::Default => "default",
        }
    }
}

/// One drawn config row: raw value, never judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigRow {
    pub(crate) key: &'static str,
    pub(crate) value: String,
    pub(crate) source: ConfigSource,
    /// Read from the current global only; the row says `global only`.
    pub(crate) global_only: bool,
}

/// The paths each source word stands for, named once in the tab header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ConfigHeader {
    /// The origin overlay, when the meta selects one.
    pub(crate) session: Option<String>,
    /// The meta-recorded file, or the current global when that row is empty.
    pub(crate) global: String,
    /// The current global, only when it differs from `global`.
    pub(crate) current_global: Option<String>,
}

/// The config tab's body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigView {
    /// No answer yet.
    Loading,
    /// The resolved table.
    Rows {
        header: ConfigHeader,
        rows: Vec<ConfigRow>,
    },
    /// One honest row naming the file that could not be read.
    Unreadable(String),
}

/// The about tab's read facts. The ae version and the links are draw-site
/// constants, so they travel no channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AboutFacts {
    pub(crate) tmux_version: String,
    pub(crate) tmux_verdict: &'static str,
    pub(crate) state_root: String,
    pub(crate) config_file: String,
    pub(crate) server: String,
}

/// A `[prompt]` text in force for a session and where it comes from: the
/// `instructions`, or the `spawn_instructions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CustomInstructions {
    /// `Global` (the meta-recorded file) or `Session` (its local overlay).
    pub(crate) source: ConfigSource,
    pub(crate) file: String,
    pub(crate) text: String,
}

/// One roster seat's line: which generic rules a launch hands it, or why ae
/// renders none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeatLine {
    pub(crate) name: String,
    pub(crate) slot: String,
    pub(crate) role: &'static str,
    pub(crate) receives: Result<&'static [Audience], String>,
}

/// What the instructions tab draws for one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Protocol {
    pub(crate) session: String,
    /// The config files the launch layering reads, global first.
    pub(crate) files: Vec<String>,
    pub(crate) custom: Option<CustomInstructions>,
    /// The `[prompt] spawn_instructions` in force: whole in the lead pair, a
    /// pointer in a worker, none in the orchestrator.
    pub(crate) spawn: Option<CustomInstructions>,
    /// The rule text each audience gets, once, with its seat facts as markers.
    pub(crate) rules: Vec<GenericRule>,
    pub(crate) seats: Vec<SeatLine>,
}

/// The instructions tab's body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstructionsView {
    /// No answer yet.
    Loading,
    /// One honest row: the session or a config file cannot be rendered from.
    Gap(String),
    Ready(Protocol),
}

/// Which scope the Statistics tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StatsScope {
    #[default]
    All,
    ThisSession,
}

impl StatsScope {
    /// The other scope.
    pub(crate) const fn flip(self) -> Self {
        match self {
            Self::All => Self::ThisSession,
            Self::ThisSession => Self::All,
        }
    }
}

/// Which page the Statistics tab shows: the recorded spawns, or one of the
/// observed skill / MCP / tool tables (#288).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StatsPage {
    #[default]
    Spawns,
    Skills,
    Mcp,
    Tools,
}

/// One title of the Statistics tab's inner row: Agents shows the recorded
/// spawns, Skills the skill table, Tools the MCP server and tool tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatsTab {
    Agents,
    Skills,
    Tools,
}

impl StatsTab {
    /// Every inner tab, in the order the row draws them.
    pub(crate) const ALL: [Self; 3] = [Self::Agents, Self::Skills, Self::Tools];

    /// The title the row draws.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Agents => "Agents",
            Self::Skills => "Skills",
            Self::Tools => "Tools",
        }
    }

    /// The inner tab a page belongs to: the MCP server and tool pages are
    /// both the Tools tab.
    pub(crate) const fn of(page: StatsPage) -> Self {
        match page {
            StatsPage::Spawns => Self::Agents,
            StatsPage::Skills => Self::Skills,
            StatsPage::Mcp | StatsPage::Tools => Self::Tools,
        }
    }

    /// The page choosing this tab shows first.
    pub(crate) const fn first_page(self) -> StatsPage {
        match self {
            Self::Agents => StatsPage::Spawns,
            Self::Skills => StatsPage::Skills,
            Self::Tools => StatsPage::Mcp,
        }
    }

    /// The tab one step along the row, wrapping.
    pub(crate) fn step(self, next: bool) -> Self {
        let at = Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0);
        let step = if next { 1 } else { Self::ALL.len() - 1 };
        Self::ALL[(at + step) % Self::ALL.len()]
    }
}

/// What the Statistics store says of one scope, beside its numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum ScopeLine {
    /// The numbers and their coverage lines; "loading" while there are none.
    #[default]
    Plain,
    /// The published numbers, some sources not yet up to date or an update
    /// in flight: never complete.
    Partial {
        pending: u64,
        listed: u64,
        updating: bool,
    },
    /// No published answer for this scope yet.
    Building,
    /// A store file damaged: the upkeep rebuilds it.
    Damaged { file: String, reason: String },
    /// The store could not be read.
    Unreadable(String),
}

impl ScopeLine {
    /// A Ready scope: plain when its sources are all up to date and no
    /// update is in flight, else partial.
    const fn progress(progress: Progress, updating: bool) -> Self {
        if progress.pending == 0 && !updating {
            Self::Plain
        } else {
            Self::Partial {
                pending: progress.pending,
                listed: progress.listed,
                updating,
            }
        }
    }

    /// A scope the store refused: damage the upkeep rebuilds, or a read
    /// failure named as it is.
    fn refused(why: &Refused) -> Self {
        match why.damage() {
            Some((file, reason)) => Self::Damaged { file, reason },
            None => Self::Unreadable(why.describe()),
        }
    }
}

/// Where the reset `r` asked for stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResetLine {
    /// Handed to the upkeep thread, its outcome not yet back.
    Requested,
    /// No upkeep thread runs to take it: it waits for one.
    Waiting,
    /// The store was reset and is being built again from the journals.
    Rebuilt,
    /// The store's lock stayed held: nothing was removed.
    Busy,
    /// The reset failed, named.
    Refused(String),
}

/// The store's status lines for both scopes, and a reset's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StoreLine {
    pub(crate) all: ScopeLine,
    pub(crate) this: ScopeLine,
    pub(crate) reset: Option<ResetLine>,
}

impl StoreLine {
    /// What `glance` shows: the numbers to draw, if any, and each scope's
    /// line. A reset's line is not the store's to say: `None`.
    pub(crate) fn of(glance: &Glance) -> (Option<Box<crate::stats::View>>, Self) {
        match glance {
            Glance::Ready {
                view,
                updating,
                all,
                this,
                ..
            } => {
                let this = match this {
                    // The view's own no-id sentence says it.
                    ThisProgress::NoUuid => ScopeLine::Plain,
                    ThisProgress::Unregistered => ScopeLine::Building,
                    ThisProgress::Damaged(why) => ScopeLine::refused(why),
                    ThisProgress::Ready(progress) => ScopeLine::progress(*progress, *updating),
                };
                let line = Self {
                    all: ScopeLine::progress(*all, *updating),
                    this,
                    reset: None,
                };
                (Some(Box::new(view.clone())), line)
            }
            Glance::Building => (None, Self::both(&ScopeLine::Building)),
            Glance::Refused(why) => (None, Self::both(&ScopeLine::refused(why))),
        }
    }

    /// The same line for both scopes.
    fn both(line: &ScopeLine) -> Self {
        Self {
            all: line.clone(),
            this: line.clone(),
            reset: None,
        }
    }
}

/// The Statistics tab's body: both scopes once read, and which one is shown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StatsBody {
    pub(crate) scope: StatsScope,
    pub(crate) view: Option<Box<crate::stats::View>>,
    pub(crate) store: StoreLine,
    /// The page `n`/`p` cycle.
    pub(crate) page: StatsPage,
    /// The active tool-statistics filter `]`/`[` step through.
    pub(crate) filter: crate::tool_stats::Filter,
    /// The shown tool-statistics page as last answered; `None` draws `loading`.
    pub(crate) tools: Option<Box<crate::tool_stats::View>>,
    /// Why this process's Statistics upkeep stopped: its numbers may be stale.
    pub(crate) stopped: Option<String>,
}

/// The `[roster]` row the picker edits.
const ORCHESTRATOR_ROW: &str = "orchestrator";

/// The meta key the orchestrator session records its seat's profile under.
const RECORDED_KEY: &str = "profile.main";

/// The orchestrator profile facts the Config tab draws and the picker offers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum OrchestratorView {
    /// No answer yet.
    #[default]
    Loading,
    /// The row can be read and edited.
    Ready(OrchestratorReady),
    /// The row cannot be edited, and why: nothing is offered.
    Unreadable(String),
}

/// What the App holds for the Statistics upkeep thread, across Settings opens.
#[derive(Debug, Default)]
pub(crate) struct UpkeepFlow {
    /// The open generation whose `r` is owed to the upkeep, not yet handed.
    pub(crate) reset: Option<u64>,
    /// Why the upkeep stopped, kept for this process: no step follows a stop,
    /// so every open of the tab says it until a reset swaps the store.
    pub(crate) stopped: Option<String>,
}

/// Where the orchestrator profile pick stands in the App: one write at a time,
/// whatever overlay is open, and the landing says which write it was.
#[derive(Debug, Default)]
pub(crate) struct OrchestratorFlow {
    /// The pick owed to the writer thread, not yet handed.
    pub(crate) pick: Option<OrchestratorPick>,
    /// The write that has not landed: the overlay generation and the profile.
    pub(crate) inflight: Option<(u64, String)>,
    /// The picker's highlight moved: the next frame keeps it on screen.
    pub(crate) reveal: bool,
}

/// What an editable orchestrator row shows and offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OrchestratorReady {
    /// `[roster] orchestrator`, as the reader binds it.
    pub(crate) configured: String,
    /// The profile the saved orchestrator session recorded, if one exists.
    pub(crate) recorded: Option<String>,
    /// Why the recorded profile is unknown while a saved session may exist: its
    /// record cannot be read, names no profile, or the lookup was incomplete.
    /// `None` with `recorded` `None` is no saved session at all.
    pub(crate) recorded_gap: Option<String>,
    /// The `[profiles]` keys a launch accepts, in config order.
    pub(crate) choices: Vec<String>,
    /// The config bytes this was read from: an apply must still find them.
    pub(crate) seen: crate::config::ConfigSeen,
    /// The file the row was read from and an apply writes.
    pub(crate) global: PathBuf,
}

/// One pick the human made, handed to the thread that writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OrchestratorPick {
    /// The overlay generation the pick was made under.
    pub(crate) generation: u64,
    /// The profile to bind.
    pub(crate) profile: String,
    /// The display read the apply compares against.
    pub(crate) seen: crate::config::ConfigSeen,
    /// The file to edit.
    pub(crate) global: PathBuf,
}

/// What became of the last pick, drawn under the picker row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OrchestratorNote {
    /// The pick of this profile was handed over and has not landed.
    Saving(String),
    /// The pick was written.
    Saved(String),
    /// The pick named what was already configured: nothing was written.
    Unchanged(String),
    /// The pick was refused, with the full reason.
    Refused(String),
}

/// Read the orchestrator profile facts: the editable row of the global file,
/// the profiles a launch accepts, and what the saved orchestrator session at
/// `meta_dir` recorded.
///
/// The editable row comes from [`crate::config::read_config_seen`] and
/// [`crate::config::roster_row_value`], so a row the writer could not place,
/// or a file it would not write, answers with its reason before any pick. The
/// profiles come from [`crate::config::parse_identity_in`], the launch
/// reader's own validation, so a config a launch refuses offers nothing.
/// `meta_dir` is the orchestrator session's record directory, not the
/// selected session's: the recorded profile is the seat `main` of that meta.
pub(crate) fn resolve_orchestrator(
    meta_dir: Option<&Path>,
    global: &Path,
    home: Option<&Path>,
) -> OrchestratorView {
    let seen = match crate::config::read_config_seen(global) {
        Ok(seen) => seen,
        Err(why) => return OrchestratorView::Unreadable(why.to_string()),
    };
    let configured = match crate::config::roster_row_value(seen.text(), ORCHESTRATOR_ROW) {
        Ok(value) => value,
        Err(why) => return OrchestratorView::Unreadable(why.to_string()),
    };
    let cfg = match crate::config::parse_identity_in(global, seen.text()) {
        Ok(cfg) => cfg,
        Err(why) => return OrchestratorView::Unreadable(why.to_string()),
    };
    let choices = crate::config::launchable_profiles(&cfg, home);
    if choices.is_empty() {
        return OrchestratorView::Unreadable(
            "no [profiles] entry resolves to a launchable command".to_owned(),
        );
    }
    let (recorded, recorded_gap) = match meta_dir.map(crate::meta::read_bytes) {
        None => (None, None),
        Some(Err(why)) => (
            None,
            Some(format!("the saved session's record cannot be read: {why}")),
        ),
        Some(Ok(bytes)) => {
            let profile = crate::lifecycle::meta_value(&bytes, RECORDED_KEY);
            if profile.is_empty() {
                (
                    None,
                    Some("the saved session records no orchestrator profile".to_owned()),
                )
            } else {
                (Some(profile), None)
            }
        }
    };
    OrchestratorView::Ready(OrchestratorReady {
        configured,
        recorded,
        recorded_gap,
        choices,
        seen,
        global: global.to_path_buf(),
    })
}

impl OrchestratorView {
    /// The view for a lookup of the orchestrator session that could not look
    /// everywhere: with no record found, the profile is unknown, not absent.
    #[must_use]
    pub(crate) fn with_incomplete_lookup(mut self) -> Self {
        if let Self::Ready(ready) = &mut self
            && ready.recorded.is_none()
            && ready.recorded_gap.is_none()
        {
            ready.recorded_gap = Some(
                "the session records could not all be read, so a saved orchestrator may exist"
                    .to_owned(),
            );
        }
        self
    }
}

/// How a row of the orchestrator block is toned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowTone {
    Plain,
    Dim,
    Head,
    Critical,
}

/// The Config tab's orchestrator block as drawn rows, and the row of the
/// highlighted choice while the picker is open. One builder serves the draw
/// and the scroll that keeps the highlight on screen, so they cannot disagree
/// about where the picker's rows are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct OrchestratorBlock {
    pub(crate) rows: Vec<(RowTone, String)>,
    /// While the picker is open: the index in `rows` of its heading and of the
    /// highlighted choice.
    pub(crate) picker: Option<(usize, usize)>,
}

/// Lay out the orchestrator block for a body `room` cells wide: the configured
/// profile, the recorded one, when a pick applies, what became of the last
/// pick and the open picker. Every row is neutralised, then wrapped, a
/// continuation row hanging two cells; nothing is cut, the panel scrolls.
pub(crate) fn orchestrator_block(bodies: &SettingsBodies, room: usize) -> OrchestratorBlock {
    let mut block = OrchestratorBlock::default();
    let put = |block: &mut OrchestratorBlock, tone: RowTone, text: &str| {
        let text = crate::board::terminal_text(text);
        if text.is_empty() {
            block.rows.push((tone, String::new()));
            return;
        }
        for (gap, piece) in crate::console::wrap::wrap(&text, room, 0) {
            block
                .rows
                .push((tone, format!("{}{piece}", " ".repeat(gap))));
        }
    };
    let ready = match &bodies.orchestrator {
        OrchestratorView::Loading => {
            put(&mut block, RowTone::Dim, "orchestrator: loading");
            return block;
        }
        OrchestratorView::Unreadable(why) => {
            put(&mut block, RowTone::Plain, &format!("orchestrator: {why}"));
            return block;
        }
        OrchestratorView::Ready(ready) => ready,
    };
    put(
        &mut block,
        RowTone::Plain,
        &format!("orchestrator = {}  (global)", ready.configured),
    );
    let recorded = match (&ready.recorded, &ready.recorded_gap) {
        (Some(profile), _) => profile.clone(),
        (None, Some(gap)) => format!("(unknown: {gap})"),
        (None, None) => "(no session)".to_owned(),
    };
    put(
        &mut block,
        RowTone::Plain,
        &format!("recorded orchestrator = {recorded}"),
    );
    put(
        &mut block,
        RowTone::Dim,
        "Next fresh start after ae end --keep-history",
    );
    put(
        &mut block,
        RowTone::Dim,
        "Pause/Resume keeps the recorded profile",
    );
    match &bodies.orchestrator_note {
        None => {}
        Some(OrchestratorNote::Saving(profile)) => {
            put(&mut block, RowTone::Dim, &format!("saving {profile}..."));
        }
        Some(OrchestratorNote::Saved(line) | OrchestratorNote::Unchanged(line)) => {
            put(&mut block, RowTone::Plain, line);
        }
        Some(OrchestratorNote::Refused(why)) => {
            put(&mut block, RowTone::Critical, &format!("not saved: {why}"));
        }
    }
    if let Some(at) = bodies.orchestrator_picker {
        let at = at.min(ready.choices.len().saturating_sub(1));
        let top = block.rows.len();
        put(&mut block, RowTone::Head, "Orchestrator profile");
        for (index, choice) in ready.choices.iter().enumerate() {
            let marker = if index == at { ">" } else { " " };
            let configured = if *choice == ready.configured {
                "  (configured)"
            } else {
                ""
            };
            if index == at {
                block.picker = Some((top, block.rows.len()));
            }
            let tone = if index == at {
                RowTone::Head
            } else {
                RowTone::Plain
            };
            put(&mut block, tone, &format!("{marker} {choice}{configured}"));
        }
        put(&mut block, RowTone::Dim, "j/k move, Enter pick, Esc cancel");
    } else {
        put(
            &mut block,
            RowTone::Dim,
            "o  choose the orchestrator profile",
        );
    }
    block
}

/// Everything the overlay draws. Cold until the first answer lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsBodies {
    /// The quota facts, laid out at draw time against the panel's own width.
    pub(crate) quota: Option<Vec<crate::quota::view::Scope>>,
    /// Set while `quota` is an earlier open's body, until this open's own answer: the line
    /// drawn above it saying how old that drawing is, or that its refresh failed.
    /// Live seats retain their own fleet snapshot age independently.
    pub(crate) quota_kept: Option<String>,
    /// Live-seat snapshot from the loader-owned fleet projection. `None` until
    /// one lands; `Some` with empty groups is a read with no live seats.
    pub(crate) live_seats: Option<crate::quota::LiveSeats>,
    pub(crate) config: ConfigView,
    /// The Config tab's orchestrator profile row and picker.
    pub(crate) orchestrator: OrchestratorView,
    /// The open picker's highlighted choice, an index into the offered ones.
    pub(crate) orchestrator_picker: Option<usize>,
    /// What became of the last pick.
    pub(crate) orchestrator_note: Option<OrchestratorNote>,
    pub(crate) about: Option<AboutFacts>,
    pub(crate) instructions: InstructionsView,
    pub(crate) stats: StatsBody,
}

impl Default for SettingsBodies {
    fn default() -> Self {
        Self {
            quota: None,
            quota_kept: None,
            live_seats: None,
            config: ConfigView::Loading,
            orchestrator: OrchestratorView::Loading,
            orchestrator_picker: None,
            orchestrator_note: None,
            about: None,
            instructions: InstructionsView::Loading,
            stats: StatsBody::default(),
        }
    }
}

/// How one key resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Meta pin, else the layered files, else the default.
    Pinned,
    /// Origin overlay, else the meta-recorded global, else the default.
    Layered,
    /// The current global only, else the default.
    GlobalOnly,
}

/// Every documented `[workspace]` key in draw order: the key, its default as
/// drawn when no source declares it, and how it resolves. Defaults are the
/// owning readers' (plan §7); this table only spells them.
const KEYS: [(&str, &str, Scope); 22] = [
    ("main", "(unset)", Scope::Layered),
    ("workers", "(unset)", Scope::Layered),
    ("layout", "vertical", Scope::Pinned),
    ("auto_upgrade", "on", Scope::GlobalOnly),
    ("auto_trust", "on", Scope::GlobalOnly),
    ("fleet_order", "(none)", Scope::GlobalOnly),
    ("restore", "on", Scope::GlobalOnly),
    ("palette", "darcula", Scope::Layered),
    ("icons", "on", Scope::Layered),
    ("theme", "on", Scope::Layered),
    ("motion", "on", Scope::Layered),
    ("chat", "on", Scope::Layered),
    ("quota", "on", Scope::Pinned),
    ("quota_every_secs", "300", Scope::Pinned),
    ("idle_nudge_secs", "300", Scope::Pinned),
    ("done_confirmations", "2", Scope::Pinned),
    (
        "auto_reseat",
        "orchestrator only at a usage limit",
        Scope::GlobalOnly,
    ),
    ("auto_reseat_sessions", "(every session)", Scope::GlobalOnly),
    ("auto_reseat_grace_secs", "600", Scope::GlobalOnly),
    ("auto_reseat_at", "95", Scope::GlobalOnly),
    ("auto_reseat_lead_at", "(auto_reseat_at)", Scope::GlobalOnly),
    ("purge_agent_history", "off", Scope::Layered),
];

/// Resolve the config tab for the session at `meta_dir`, whose current
/// global is `current_global`. `launch > session > global > default`; a
/// missing file contributes nothing, an unreadable or unparsable one turns
/// the whole tab into its one honest row. With no session the tab is the
/// current global alone; a meta that cannot be read leaves its sources
/// unknown — one honest row, never guessed defaults.
pub(crate) fn resolve_config(meta_dir: Option<&Path>, current_global: &Path) -> ConfigView {
    let bytes = match meta_dir.map(|dir| (dir, crate::meta::read_bytes(dir))) {
        None => Vec::new(),
        Some((_, Ok(bytes))) => bytes,
        Some((dir, Err(why))) => {
            return ConfigView::Unreadable(format!(
                "{}: {}",
                crate::store::open(dir).meta_path().display(),
                why.to_string().escape_debug()
            ));
        }
    };
    let origin = crate::lifecycle::meta_value(&bytes, "origin");
    let overlay = meta_dir
        .filter(|_| selects_overlay(&bytes))
        .and_then(|dir| crate::config::local_overlay(dir, &origin));
    let plan = ConfigPlan::of(&bytes, overlay, current_global);
    let mut read = BTreeMap::new();
    for file in plan.files() {
        match workspace_entries(&file, crate::config::read_global_text(&file)) {
            Ok(entries) => drop(read.insert(file, entries)),
            Err(why) => return ConfigView::Unreadable(why),
        }
    }
    plan.view(&read)
}

/// One config file as read: its text, `None` when there is no file, or why it
/// could not be read.
type FileRead = Result<Option<String>, String>;

/// The `[workspace]` entries one file declares, last wins; `None` is a
/// declaration outside the entry grammar.
type Entries = BTreeMap<String, Option<String>>;

/// The `[workspace]` keys a launch pins in the session meta.
const PINNED: [&str; 5] = [
    "layout",
    "quota",
    "quota_every_secs",
    "idle_nudge_secs",
    "done_confirmations",
];

/// Whether `meta` selects a local overlay at all: an `origin` or a
/// `local_config` row. A meta naming neither reads no local file, so the app's
/// working directory never decides.
fn selects_overlay(meta: &[u8]) -> bool {
    let value = |key| crate::lifecycle::meta_value(meta, key);
    !value("origin").is_empty() || !value(crate::config::LOCAL_CONFIG_KEY).is_empty()
}

/// What the config tab reads for one session, decided from its meta alone:
/// the launch pins, the selected overlay, the file `global` stands for and
/// the current global. [`resolve_config`] reads [`Self::files`];
/// [`Self::view`] decides every row from what was read, reading nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigPlan {
    /// The non-empty meta rows of the [`PINNED`] keys.
    pins: BTreeMap<&'static str, String>,
    /// The overlay the meta selected.
    overlay: Option<PathBuf>,
    /// The meta-recorded global, else the current global.
    global: PathBuf,
    current: PathBuf,
}

impl ConfigPlan {
    /// Plan the tab from `meta` (empty with no session), the `overlay` it
    /// selected and the `current` global. An empty pin row is no pin.
    pub(crate) fn of(meta: &[u8], overlay: Option<PathBuf>, current: &Path) -> Self {
        let value = |key| crate::lifecycle::meta_value(meta, key);
        let pins = PINNED
            .into_iter()
            .map(|key| (key, value(key)))
            .filter(|(_, pin)| !pin.is_empty())
            .collect();
        let recorded = value("config");
        let global = if recorded.is_empty() {
            current.to_path_buf()
        } else {
            PathBuf::from(recorded)
        };
        Self {
            pins,
            overlay,
            global,
            current: current.to_path_buf(),
        }
    }

    /// The files to read, each once, in the order a failure is named: the
    /// overlay, the global, the current global.
    pub(crate) fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = Vec::new();
        for candidate in self.overlay.iter().chain([&self.global, &self.current]) {
            if !files.contains(candidate) {
                files.push(candidate.clone());
            }
        }
        files
    }

    /// The rows from the entries `read` holds for each file. `launch >
    /// session > global > default` for a pinned key, `session > global >
    /// default` for a layered one, the current global alone for a global-only
    /// one; a file `read` lacks declares nothing.
    pub(crate) fn view(&self, read: &BTreeMap<PathBuf, Option<Entries>>) -> ConfigView {
        let entries = |file: &PathBuf| read.get(file).and_then(Option::as_ref);
        let overlay_entries = self.overlay.as_ref().and_then(entries);
        let global_entries = entries(&self.global);
        let current_entries = entries(&self.current);
        let rows = KEYS
            .iter()
            .map(|(key, default, scope)| match scope {
                Scope::Pinned => match self.pins.get(key) {
                    Some(pin) => row(key, pin.clone(), ConfigSource::Launch, false),
                    None => layered_row(key, default, overlay_entries, global_entries),
                },
                Scope::Layered => layered_row(key, default, overlay_entries, global_entries),
                Scope::GlobalOnly if *key == "auto_reseat" && current_entries.is_none() => {
                    row(key, "off".to_owned(), ConfigSource::Default, true)
                }
                Scope::GlobalOnly => {
                    let (value, source) = current_entries
                        .and_then(|entries| declared(entries, key))
                        .map_or_else(
                            || ((*default).to_owned(), ConfigSource::Default),
                            |value| (value, ConfigSource::Global),
                        );
                    row(key, value, source, true)
                }
            })
            .collect();
        ConfigView::Rows {
            header: ConfigHeader {
                session: self.overlay.as_ref().map(|path| path.display().to_string()),
                global: self.global.display().to_string(),
                current_global: (self.global != self.current)
                    .then(|| self.current.display().to_string()),
            },
            rows,
        }
    }
}

/// Resolve the instructions tab for session `name` whose records sit at
/// `meta_dir`: the custom instructions in force, the generic rules
/// `render::generic_rules` hands each audience from the records now, and for
/// every roster seat which of them it receives. A session, config file or
/// seat it cannot render from is a named gap, never a guess.
pub(crate) fn resolve_instructions(meta_dir: Option<&Path>, name: &str) -> InstructionsView {
    let gap = InstructionsView::Gap;
    let Some(dir) = meta_dir else {
        return gap(format!("{name}: no records on this machine"));
    };
    let bytes = match crate::meta::read_bytes(dir) {
        Ok(bytes) => bytes,
        Err(why) => {
            return gap(format!(
                "{}: {}",
                crate::store::open(dir).meta_path().display(),
                why.to_string().escape_debug()
            ));
        }
    };
    let local = crate::config::local_overlay(dir, &crate::lifecycle::meta_value(&bytes, "origin"));
    let plan = InstructionsPlan::of(&bytes, local.as_deref());
    // One read per file: both prompt winners resolve from these validated texts
    // (see [`InstructionsPlan::view`]).
    let mut texts = Vec::new();
    for file in plan.files() {
        match prompt_text(file, crate::config::read_global_text(file)) {
            Ok(text) => texts.push(text),
            Err(why) => return gap(why),
        }
    }
    // ONE meta snapshot decides both what each seat is and which rules the
    // tab lists, so a ready tab names no audience its rules lack.
    let mut view = plan.view(name, Some(dir), &bytes, &texts);
    if let InstructionsView::Ready(protocol) = &mut view {
        protocol.rules = crate::render::generic_rules_from(dir, &bytes, plan.files());
    }
    view
}

/// What the instructions tab reads for one session, decided from its meta
/// alone: the config files a launch layers, global first, and the source word
/// each stands for. [`resolve_instructions`] reads [`Self::files`];
/// [`Self::view`] decides the tab from what was read, reading nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstructionsPlan {
    files: Vec<PathBuf>,
    sources: Vec<ConfigSource>,
}

impl InstructionsPlan {
    /// Plan from `meta` and the `local` overlay it selected. Only the meta's
    /// `config` row is a global: with none, no file stands in for it.
    pub(crate) fn of(meta: &[u8], local: Option<&Path>) -> Self {
        let recorded = crate::lifecycle::meta_value(meta, "config");
        let global = (!recorded.is_empty()).then(|| PathBuf::from(recorded));
        let files = crate::config::ctx_config_files(global.as_deref(), local);
        let sources = global
            .iter()
            .map(|_| ConfigSource::Global)
            .chain(local.iter().map(|_| ConfigSource::Session))
            .collect();
        Self { files, sources }
    }

    /// The config files in layering order: the recorded global, then the
    /// local overlay.
    pub(crate) fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// The tab for session `name` from `meta` and `texts`, one per
    /// [`Self::files`] entry as [`prompt_text`] passed it (`None`: no file).
    /// The winners are render's own rule over those texts. The generic rules
    /// are left empty: the caller reads them for a `Ready` tab alone. `dir` is
    /// where the records sit: with it each seat is classified as a launch
    /// renders it ([`crate::render::seat_role_of`], so the proved orchestrator
    /// reads as such); without it the delivery classification stands.
    pub(crate) fn view(
        &self,
        name: &str,
        dir: Option<&Path>,
        meta: &[u8],
        texts: &[Option<String>],
    ) -> InstructionsView {
        let read: Vec<(&Path, Option<&str>)> = self
            .files
            .iter()
            .enumerate()
            .map(|(at, file)| (file.as_path(), texts.get(at).and_then(Option::as_deref)))
            .collect();
        let in_force = |won: Option<(usize, String)>| {
            won.and_then(|(at, text)| {
                Some(CustomInstructions {
                    source: *self.sources.get(at)?,
                    file: self.files.get(at)?.display().to_string(),
                    text,
                })
            })
        };
        // A Settings-only delta (lead ruling, review ae-20261128T080318Z-8c25dfc5):
        // both winners come from the texts this tab validated, one read per file,
        // where the tab used to read each file again through render's own reader.
        // A file changed between the two reads now shows its validated text. A
        // launch still reads through `render::prompt_instructions`, and the
        // generic rules below keep their own reads.
        let custom = in_force(crate::render::prompt_instructions_in(&read));
        let spawn = in_force(crate::render::spawn_instructions_in(&read));
        let session = crate::lifecycle::meta_value(meta, "session");
        let session = if session.is_empty() {
            name.to_owned()
        } else {
            session
        };
        let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(meta));
        if parsed.roster().is_empty() {
            return InstructionsView::Gap(format!("{session}: the records name no seats"));
        }
        let seats = parsed
            .roster()
            .iter()
            .map(|entry| {
                let role = dir.map_or_else(
                    || crate::render::seat_role(meta, &entry.slot),
                    |dir| crate::render::seat_role_of(dir, meta, &entry.slot),
                );
                SeatLine {
                    name: entry.name.clone(),
                    slot: entry.slot.clone(),
                    role: role.word(),
                    receives: receives(&entry.slot, role),
                }
            })
            .collect();
        InstructionsView::Ready(Protocol {
            session,
            files: self
                .files
                .iter()
                .map(|file| file.display().to_string())
                .collect(),
            custom,
            spawn,
            rules: Vec::new(),
            seats,
        })
    }
}

/// The generic rules a seat of `role` receives, or the fact that stops it.
fn receives(slot: &str, role: crate::render::SeatRole) -> Result<&'static [Audience], String> {
    if role == crate::render::SeatRole::Other || !crate::requests::is_slot(slot) {
        return Err("unknown slot: ae renders no protocol for it".to_owned());
    }
    Ok(role.receives())
}

/// One config file as the instructions tab takes it: its text, `None` when
/// there is no file. A read failure, or a text that is not config text, names
/// the file and the reason. Only the verdict is taken from the generic
/// reader: the text a launch injects is `render`'s own grammar.
fn prompt_text(file: &Path, read: FileRead) -> Result<Option<String>, String> {
    let text = read.map_err(|why| format!("{}: {why}", file.display()))?;
    if let Some(text) = &text {
        crate::config::section_entries(file, text, "prompt")
            .map_err(|why| format!("{}: {}", file.display(), why.escape_debug()))?;
    }
    Ok(text)
}

/// One layered row: the overlay wins over the meta-recorded global, which
/// wins over the default.
fn layered_row(
    key: &str,
    default: &str,
    overlay: Option<&BTreeMap<String, Option<String>>>,
    global: Option<&BTreeMap<String, Option<String>>>,
) -> ConfigRow {
    let (value, source) = overlay
        .and_then(|entries| declared(entries, key))
        .map(|value| (value, ConfigSource::Session))
        .or_else(|| {
            global
                .and_then(|entries| declared(entries, key))
                .map(|value| (value, ConfigSource::Global))
        })
        .unwrap_or_else(|| (default.to_owned(), ConfigSource::Default));
    row(key, value, source, false)
}

fn row(key: &str, value: String, source: ConfigSource, global_only: bool) -> ConfigRow {
    let key = KEYS
        .iter()
        .find(|(known, _, _)| *known == key)
        .map_or("unknown", |(known, _, _)| *known);
    ConfigRow {
        key,
        value,
        source,
        global_only,
    }
}

/// The value `entries` last declares for `key`: a declaration outside the
/// entry grammar reads `unusable`, never absent.
fn declared(entries: &BTreeMap<String, Option<String>>, key: &str) -> Option<String> {
    entries
        .get(key)
        .map(|value| value.clone().unwrap_or_else(|| "unusable".to_owned()))
}

/// The `[workspace]` entries `file` declares, from its `read`, last wins. A
/// missing file leaves auto reseat off even though an empty file enables
/// the orchestrator's limit move.
fn workspace_entries(file: &Path, read: FileRead) -> Result<Option<Entries>, String> {
    let text = read.map_err(|why| format!("{}: {why}", file.display()))?;
    let Some(text) = text else {
        return Ok(None);
    };
    let entries = crate::config::section_entries(file, &text, "workspace")
        .map_err(|why| format!("{}: {}", file.display(), why.escape_debug()))?;
    let mut last = BTreeMap::new();
    for entry in entries {
        last.insert(entry.key, entry.value);
    }
    Ok(Some(last))
}

#[cfg(test)]
mod precedence_spec;
