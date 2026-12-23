//! `_session-menu` — the forward chain behind a right-click on one session's
//! status range.
//!
//! The steps, each its own process, each carrying the SAME captured facts as
//! literal arguments:
//!
//! 1. `show` reads the clicked session's records read-only, then takes ONE
//!    final clicker proof, then draws the centred root menu — or, with
//!    `--activity` / `--memos` / `--board`, one read-only dialog — against the dimensions
//!    that proof returned; with no launcher the status binding keeps tmux's
//!    own native draw instead.
//! 2. `confirm` proves the captured facts still describe the live world, then
//!    draws a second centred menu on the SAME client: Cancel first, the exact
//!    consequence in the middle, the destructive row last. An `end` confirm
//!    mints one closed consequence word from the frozen plan and carries it to
//!    `apply` as `--consequence`.
//! 3. `apply` re-proves everything, then hands the operation to the EXISTING
//!    detached lifecycle owner, which proves it once more under that session's
//!    lifecycle lock before anything is killed. An `end` apply also refuses
//!    when the word the live plan now spells differs from the one the human
//!    read.
//!
//! No step invents identity. A menu row carries what the click saw; every
//! later step either matches it against the live server or refuses on the
//! client that asked.

use std::io::{self, Write};
use std::path::Path;

use crate::inventory::ServerId;

/// The context menu's recoverable destructive action: the agents stop, the
/// session stays and resumes.
pub const STOP: &str = "stop";

/// The context menu's retiring action: the session leaves the session list and
/// its history stays in the archive. It reaches the existing End owner.
pub const END: &str = "end";

/// The settings menu's recoverable orchestrator pause.
pub const PAUSE_ORCHESTRATOR: &str = "pause-orchestrator";

/// The exit status of an End step that refused. It is the value the CLI shell
/// names `EXIT_FAILED`, spelled here because this layer may not name the shell.
const END_REFUSED: u8 = 1;

/// The chain's three steps, as the row or binding that queues each one spells
/// them.
pub const SHOW: &str = "show";
pub const CONFIRM: &str = "confirm";
pub const APPLY: &str = "apply";

/// The root menu's Flip row. The label and key are exactly the binding's own,
/// so a delegated draw is indistinguishable from the native one.
pub const FLIP_ROW_LABEL: &str = "Flip lead/colead panes";
pub const FLIP_ROW_KEY: &str = "f";

/// How many declaration rows the root draws before it counts the rest.
pub const STATE_ROWS_MAX: usize = 3;

/// The most cells one declaration's state value keeps in a root row.
const STATE_VALUE_CELLS: usize = 24;

/// The most cells one declaration's billing actor keeps in a root row.
const STATE_ACTOR_CELLS: usize = 24;

/// The most cells one declaration's reason keeps in a root row.
const STATE_REASON_CELLS: usize = 60;

/// The most cells one fact value keeps in a root row.
const FACT_VALUE_CELLS: usize = 60;

/// How many records the Activity dialog keeps, newest first; a short client
/// drops the oldest until the dialog fits.
const ACTIVITY_ROWS_MAX: usize = 30;

/// How many topics the Memos dialog keeps, newest first; same degrade.
const MEMO_ROWS_MAX: usize = 30;

/// The most cells the Activity dialog's actor column keeps.
const ACTIVITY_ACTOR_CELLS: usize = 16;

/// The most cells the Activity dialog's kind column keeps: `effort-restored`
/// fits exactly, so no curated kind ever clips.
const ACTIVITY_KIND_CELLS: usize = 15;

/// The most cells the Memos dialog's topic column keeps.
const MEMO_TOPIC_CELLS: usize = 16;

/// How many turns the Board dialog keeps, newest first; a short client
/// drops the oldest until the dialog fits.
pub const BOARD_ROWS_MAX: usize = 30;

/// The most cells the Board dialog's seat column keeps: `colead prior 12`
/// fits, so a curated seat with any plausible generation never clips.
const BOARD_SEAT_CELLS: usize = 16;

/// The most cells a Board coverage gap keeps of its actor and its reason:
/// gaps render as-is, so both arrive bounded.
const BOARD_GAP_ACTOR_CELLS: usize = 40;
const BOARD_GAP_REASON_CELLS: usize = 100;

/// The most cells a dialog's text column takes, whatever the client offers:
/// a READABILITY bound, not a technical or tmux limit — uncapped, a wide
/// client would draw wall-wide rows that are harder to scan. The client's
/// own room still binds narrower windows through `text_cells`.
const DIALOG_TEXT_CELLS_MAX: usize = 160;

/// The separator between aligned dialog columns.
const DIALOG_COLUMN_SEP: &str = " · ";

/// Activity's fixed columns: age (uncapped — the age grammar peaks at three
/// cells), actor, kind. The last column is always text on a client budget.
pub const ACTIVITY_FIXED_CAPS: &[usize] = &[usize::MAX, ACTIVITY_ACTOR_CELLS, ACTIVITY_KIND_CELLS];

/// Memos' fixed columns: age, topic.
pub const MEMO_FIXED_CAPS: &[usize] = &[usize::MAX, MEMO_TOPIC_CELLS];

/// Board's fixed columns: age, seat. The preview composes at render time,
/// with its marker room reserved through the final width.
const BOARD_FIXED_CAPS: &[usize] = &[usize::MAX, BOARD_SEAT_CELLS];

/// One dialog row BEFORE alignment: raw cells, or a named gap. Gaps render
/// as-is; cells align over the rows actually drawn, never over dropped ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellRow {
    Cells(Vec<String>),
    Gap(String),
}

/// The event kinds a human cares about; the docs name what is not.
const ACTIVITY_KINDS: [&str; 16] = [
    "state",
    "done",
    "goal",
    "spawn",
    "retire",
    "relaunch",
    "reseat",
    crate::refresh_facts::ACTION,
    "ask",
    "review",
    "reply",
    "watchdog-start",
    "watchdog-stop",
    "effort-applied",
    "effort-restored",
    "effort-failed",
];

/// The context-menu row that starts the stop chain. ASCII, because the row is
/// drawn from a server-global binding that no session's look reaches.
pub const STOP_ROW_LABEL: &str = "Stop session...";

/// The context-menu row that starts the end chain, drawn like the Stop row.
pub const END_ROW_LABEL: &str = "End session...";

/// How long a built confirmation stays answerable, in seconds.
///
/// The human is being asked a question about a live session; an answer given
/// long after the question was posed is about a world that may have moved. The
/// deadline is stamped once, when the confirmation is BUILT, and carried
/// unchanged through the apply and the detached supervisor.
pub const CONFIRM_WINDOW_SECS: i64 = 120;

/// The usage line, for an argv this module cannot read.
pub const USAGE: &str = "Usage: _session-menu <show|confirm|apply> --client <name> --client-pid <pid> --session <name> --session-id <$id> --pane <%id> --server-pid <pid> --server-start <epoch> [show takes only --activity, --memos or --board; confirm takes --action <stop|end|pause-orchestrator>; apply takes --action, --uuid <uuid>, --deadline <epoch> and, for end, --consequence <word>]";

/// What one `show` draws: the root or one read-only dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowView {
    Root,
    Activity,
    Memos,
    Board,
}

/// The facts one click captured, proven against this crate's grammars.
///
/// Every field is an IDENTITY, not a hint: the pair of server fields says
/// which tmux server the click happened on, the client pair says which
/// attachment asked, and the session pair says which session was clicked. A
/// later step that cannot match all three refuses rather than choosing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    /// The action word: ordinary Stop, End, or orchestrator Pause.
    pub action: String,
    /// The invoking client's tmux name, normally its tty path.
    pub client: String,
    /// That client's process, which separates one attachment from the next
    /// attachment on the same tty.
    pub client_pid: String,
    /// The clicked session's name.
    pub session: String,
    /// The clicked session's tmux id, which a rename does not change.
    pub session_id: String,
    /// The pane the click resolved to — the menu's command context.
    pub pane: String,
    /// The tmux server's process.
    pub server_pid: String,
    /// The epoch second that server started.
    pub server_start: String,
    /// ae's own session identity, snapshotted when the confirmation is built.
    pub uuid: String,
    /// The epoch second after which the confirmation is stale.
    pub deadline: i64,
    /// What the End confirmation said ending would do, as the closed word
    /// [`crate::lifecycle::end::EndExpectation::consequence`] names: minted by
    /// `confirm`, carried by `apply` for `end` alone, empty for every other
    /// action.
    pub consequence: String,
}

/// What a captured argv failed to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The argv is not this grammar at all.
    Usage(String),
    /// The argv parsed, but a field is not the shape ae admits.
    Field(String),
}

impl Refusal {
    /// The message a human reads.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Usage(text) | Self::Field(text) => text,
        }
    }

    /// The exit code this refusal carries.
    #[must_use]
    pub const fn code(&self) -> u8 {
        match self {
            Self::Usage(_) => crate::entry::EXIT_USAGE,
            Self::Field(_) => crate::entry::EXIT_FAILED,
        }
    }
}

/// Which step of the chain an argv asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Prove the click, then draw the root or one dialog read-only.
    Show(ShowView),
    /// Prove the capture, then ask the human.
    Confirm,
    /// Prove the capture and the human's answer, then hand it over.
    Apply,
}

/// A client name is a tmux target word and reaches a shell, so it is an
/// allowlist: the tty paths tmux mints, and nothing that could become syntax.
fn client_name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/:+-".contains(&b))
}

/// Read one `--flag <value>` pair into `slot`, refusing a repeat.
fn take(slot: &mut Option<String>, flag: &str, value: Option<&String>) -> Result<(), Refusal> {
    if slot.is_some() {
        return Err(Refusal::Usage(format!("{flag} may be given only once")));
    }
    let Some(value) = value else {
        return Err(Refusal::Usage(format!("{flag} requires a value")));
    };
    *slot = Some(value.clone());
    Ok(())
}

/// A positive decimal, or the refusal naming the flag that was not one.
fn positive(flag: &str, value: &str) -> Result<i64, Refusal> {
    value
        .parse::<i64>()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| Refusal::Field(format!("{flag} is not a positive number: {value:?}")))
}

/// Parse and PROVE one step's argv.
///
/// # Errors
/// Returns the refusal describing the first word or field that is not this
/// grammar.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered grammar: every captured field is read and proven in one place"
)]
pub fn parse(tail: &[String]) -> Result<(Step, Captured), Refusal> {
    let Some((step, rest)) = tail.split_first() else {
        return Err(Refusal::Usage(USAGE.to_owned()));
    };
    let mut step = match step.as_str() {
        SHOW => Step::Show(ShowView::Root),
        CONFIRM => Step::Confirm,
        APPLY => Step::Apply,
        other => {
            return Err(Refusal::Usage(format!("unknown step {other:?}. {USAGE}")));
        }
    };
    let mut action = None;
    let mut client = None;
    let mut client_pid = None;
    let mut session = None;
    let mut session_id = None;
    let mut pane = None;
    let mut server_pid = None;
    let mut server_start = None;
    let mut uuid = None;
    let mut deadline = None;
    let mut consequence = None;
    let mut index = 0;
    while index < rest.len() {
        let flag = rest[index].as_str();
        // The dialog words are valueless, take no slot, and belong to show.
        if flag == "--activity" || flag == "--memos" || flag == "--board" {
            if !matches!(step, Step::Show(ShowView::Root)) {
                return Err(Refusal::Usage(
                    "a dialog word opens one dialog, once, on show alone".to_owned(),
                ));
            }
            step = Step::Show(if flag == "--activity" {
                ShowView::Activity
            } else if flag == "--memos" {
                ShowView::Memos
            } else {
                ShowView::Board
            });
            index += 1;
            continue;
        }
        let value = rest.get(index + 1);
        let slot = match flag {
            "--action" => &mut action,
            "--client" => &mut client,
            "--client-pid" => &mut client_pid,
            "--session" => &mut session,
            "--session-id" => &mut session_id,
            "--pane" => &mut pane,
            "--server-pid" => &mut server_pid,
            "--server-start" => &mut server_start,
            "--uuid" => &mut uuid,
            "--deadline" => &mut deadline,
            "--consequence" => &mut consequence,
            other => {
                return Err(Refusal::Usage(format!("unknown flag {other:?}. {USAGE}")));
            }
        };
        take(slot, flag, value)?;
        index += 2;
    }
    let missing = |flag: &str| Refusal::Usage(format!("{flag} is required. {USAGE}"));
    if action
        .as_deref()
        .is_some_and(|action| ![STOP, END, PAUSE_ORCHESTRATOR].contains(&action))
    {
        return Err(Refusal::Field(format!(
            "unsupported action {:?} — this menu offers {STOP:?}, {END:?} or {PAUSE_ORCHESTRATOR:?}",
            action.as_deref().unwrap_or_default()
        )));
    }
    let client = client.ok_or_else(|| missing("--client"))?;
    if !client_name_is_valid(&client) {
        return Err(Refusal::Field(format!(
            "{client:?} is not a tmux client name ae will address"
        )));
    }
    let client_pid = client_pid.ok_or_else(|| missing("--client-pid"))?;
    positive("--client-pid", &client_pid)?;
    let session = session.ok_or_else(|| missing("--session"))?;
    if !crate::lifecycle::name_is_valid(&session) {
        return Err(Refusal::Field(format!(
            "{session:?} is not an ae session name"
        )));
    }
    let session_id = session_id.ok_or_else(|| missing("--session-id"))?;
    if !crate::tmux::session_id_is_valid(&session_id) {
        return Err(Refusal::Field(format!(
            "{session_id:?} is not a tmux session id"
        )));
    }
    let pane = pane.ok_or_else(|| missing("--pane"))?;
    if !crate::tmux::pane_id_is_valid(&pane) {
        return Err(Refusal::Field(format!("{pane:?} is not a tmux pane id")));
    }
    let server_pid = server_pid.ok_or_else(|| missing("--server-pid"))?;
    positive("--server-pid", &server_pid)?;
    let server_start = server_start.ok_or_else(|| missing("--server-start"))?;
    positive("--server-start", &server_start)?;
    let (action, uuid, deadline, consequence) = match step {
        Step::Show(_) => {
            if action.is_some() || uuid.is_some() || deadline.is_some() || consequence.is_some() {
                return Err(Refusal::Usage(
                    "show reads the captured facts alone; it takes no --action, --uuid, --deadline or --consequence"
                        .to_owned(),
                ));
            }
            (String::new(), String::new(), 0, String::new())
        }
        Step::Confirm => {
            if uuid.is_some() || deadline.is_some() || consequence.is_some() {
                return Err(Refusal::Usage(
                    "confirm mints --uuid, --deadline and --consequence; it does not take them"
                        .to_owned(),
                ));
            }
            (
                action.ok_or_else(|| missing("--action"))?,
                String::new(),
                0,
                String::new(),
            )
        }
        Step::Apply => {
            let action = action.ok_or_else(|| missing("--action"))?;
            let uuid = uuid.ok_or_else(|| missing("--uuid"))?;
            let canonical = crate::archive::canonical_uuid(&uuid);
            if canonical.is_empty() {
                return Err(Refusal::Field(format!("{uuid:?} is not a session uuid")));
            }
            let deadline = deadline.ok_or_else(|| missing("--deadline"))?;
            let consequence = match (action == END, consequence) {
                (true, Some(word)) if crate::lifecycle::end::consequence_is_valid(&word) => word,
                (true, Some(word)) => {
                    return Err(Refusal::Field(format!(
                        "{word:?} is not a consequence word ae offers"
                    )));
                }
                (true, None) => return Err(missing("--consequence")),
                (false, None) => String::new(),
                (false, Some(_)) => {
                    return Err(Refusal::Usage(
                        "only an end apply carries --consequence".to_owned(),
                    ));
                }
            };
            (
                action,
                canonical,
                positive("--deadline", &deadline)?,
                consequence,
            )
        }
    };
    Ok((
        step,
        Captured {
            action,
            client,
            client_pid,
            session,
            session_id,
            pane,
            server_pid,
            server_start,
            uuid,
            deadline,
            consequence,
        },
    ))
}

impl Captured {
    /// The argv the confirmation's destructive row runs, with the identity
    /// this step proved, the deadline it stamped and, for `end`, the
    /// consequence it showed.
    #[must_use]
    pub fn apply_argv(&self, core: &Path, uuid: &str, deadline: i64) -> Vec<String> {
        let mut argv = vec![
            core.display().to_string(),
            crate::cli::SESSION_MENU.to_owned(),
            APPLY.to_owned(),
            "--action".to_owned(),
            self.action.clone(),
            "--client".to_owned(),
            self.client.clone(),
            "--client-pid".to_owned(),
            self.client_pid.clone(),
            "--session".to_owned(),
            self.session.clone(),
            "--session-id".to_owned(),
            self.session_id.clone(),
            "--pane".to_owned(),
            self.pane.clone(),
            "--server-pid".to_owned(),
            self.server_pid.clone(),
            "--server-start".to_owned(),
            self.server_start.clone(),
            "--uuid".to_owned(),
            uuid.to_owned(),
            "--deadline".to_owned(),
            deadline.to_string(),
        ];
        if !self.consequence.is_empty() {
            argv.push("--consequence".to_owned());
            argv.push(self.consequence.clone());
        }
        argv
    }
}

/// The room one menu needs on a client, in columns and rows.
///
/// tmux does NOT refuse a row it cannot fit: `menu_add_item` trims the text to
/// the client's width less its borders, and less the key column when it keeps
/// one, before the menu is ever prepared. A drawn confirmation is therefore no
/// proof that the consequence on it is legible — so ae measures the rows it is
/// about to ask for and refuses the question rather than asking half of it.
///
/// Source: <https://raw.githubusercontent.com/tmux/tmux/3.4/menu.c> lines
/// 84-109 (the trim) and 449-450 (the fit).
#[must_use]
pub fn menu_budget(menu: &crate::tmux::Menu) -> (usize, usize) {
    // 4: the two border columns and the one space of padding each side.
    const BORDERS: usize = 4;
    // 3: the space and the two brackets tmux puts around a row's key.
    const KEY_BRACKETS: usize = 3;
    let width = menu
        .items
        .iter()
        .map(|item| {
            let key = if item.key.is_empty() {
                0
            } else {
                item.key.chars().count() + KEY_BRACKETS
            };
            item.label.chars().count() + BORDERS + key
        })
        .chain(std::iter::once(menu.title.chars().count() + BORDERS))
        .max()
        .unwrap_or(BORDERS);
    // Two border rows, and one status line ae must not draw over.
    (width, menu.items.len() + 3)
}

/// The rows of the stop confirmation, Cancel first and destructive last.
#[must_use]
pub fn stop_confirmation(session: &str, apply: &str) -> crate::tmux::Menu {
    crate::tmux::Menu {
        title: format!("Stop session '{session}'?"),
        title_style: String::new(),
        items: vec![
            crate::tmux::MenuItem {
                label: "Cancel".to_owned(),
                key: "c".to_owned(),
                // Cancel QUEUES NOTHING. Dismissing the menu and choosing this
                // row must be the same act.
                action: crate::tmux::MenuAction::Run(String::new()),
            },
            crate::tmux::MenuItem {
                label: String::new(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: format!("Stops the ae session '{session}' and its agents."),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: "Its state, worktree and conversations are PRESERVED.".to_owned(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: "Agents mid-turn are interrupted; resume it with 'ae'.".to_owned(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: String::new(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: format!("Stop '{session}' now"),
                // A key of its own, never the one Cancel or Flip answers to.
                key: "S".to_owned(),
                action: crate::tmux::MenuAction::Run(apply.to_owned()),
            },
        ],
    }
}

/// The state-preserving confirmation for the proven orchestrator role.
#[must_use]
pub fn pause_confirmation(session: &str, apply: &str) -> crate::tmux::Menu {
    let resume = if session == crate::orchestrator::ORCHESTRATOR_SESSION {
        "Resume it with 'ae orchestrator --no-attach'.".to_owned()
    } else {
        format!("Resume it with 'ae {session} --no-attach'.")
    };
    crate::tmux::Menu {
        title: format!("Pause orchestrator '{session}'?"),
        title_style: String::new(),
        items: vec![
            crate::tmux::MenuItem {
                label: "Cancel".to_owned(),
                key: "c".to_owned(),
                action: crate::tmux::MenuAction::Run(String::new()),
            },
            crate::tmux::MenuItem {
                label: String::new(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: "Stops the orchestrator session and its agents.".to_owned(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: "Its state, worktree and conversations are PRESERVED.".to_owned(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: resume,
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: String::new(),
                key: String::new(),
                action: crate::tmux::MenuAction::Disabled,
            },
            crate::tmux::MenuItem {
                label: format!("Pause '{session}' now"),
                key: "P".to_owned(),
                action: crate::tmux::MenuAction::Run(apply.to_owned()),
            },
        ],
    }
}

/// The rows of the end confirmation, Cancel first and destructive last: what
/// ending does in `consequence`'s own words, then the one row that ends it.
#[must_use]
pub fn end_confirmation(session: &str, consequence: &[String], apply: &str) -> crate::tmux::Menu {
    let disabled = |label: String| crate::tmux::MenuItem {
        label,
        key: String::new(),
        action: crate::tmux::MenuAction::Disabled,
    };
    let mut items = vec![
        crate::tmux::MenuItem {
            label: "Cancel".to_owned(),
            key: "c".to_owned(),
            // Cancel QUEUES NOTHING, and it is the row tmux focuses first.
            action: crate::tmux::MenuAction::Run(String::new()),
        },
        disabled(String::new()),
    ];
    items.extend(consequence.iter().cloned().map(disabled));
    items.push(disabled(String::new()));
    items.push(crate::tmux::MenuItem {
        label: format!("End '{session}' now"),
        // A key of its own, never the one Cancel, Flip, Stop or Pause answers to.
        key: "E".to_owned(),
        action: crate::tmux::MenuAction::Run(apply.to_owned()),
    });
    crate::tmux::Menu {
        title: format!("End session '{session}'?"),
        title_style: String::new(),
        items,
    }
}

/// What ONE `meta` read said — the correlation source, never read twice.
///
/// A non-regular node is classified BEFORE any open: a symlink is never
/// followed and a FIFO is never opened, so a hostile `meta` cannot block the
/// draw. The bytes are parsed only when they came from a regular file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaSource {
    /// No `meta` in the state directory.
    Absent,
    /// A `meta` that exists and could not be read, in the observed shape or as
    /// bytes. The reason is rendered into the gap row.
    Unreadable(String),
    /// The parsed roster names, the canonical `session_id` the same bytes
    /// carry, and the facts block. An empty uuid means the document records no
    /// usable identity; an empty fact means the document does not record it.
    Parsed {
        /// The canonical `session_id`, or empty.
        uuid: String,
        /// The roster actors, in meta order.
        actors: Vec<String>,
        /// The recorded `mode=`, or empty.
        mode: String,
        /// The recorded `origin=`, or empty.
        origin: String,
        /// The recorded `work_dir=`, or empty.
        work_dir: String,
        /// The recorded `branch=`, or empty. No producer writes one today, so
        /// the row is dormant until one does.
        branch: String,
        /// The `Meta` parsed from these same bytes: the snapshot the board
        /// owner reads when the caller supplies it, so the correlated bytes
        /// and the read rows are one read, never two. Boxed: the enum would
        /// otherwise jump to the `Meta` footprint on every menu draw.
        meta: Box<crate::meta::Meta>,
    },
}

impl MetaSource {
    /// Classify one session's meta: the node first, then the bytes, then the
    /// roster and the identity from those SAME bytes.
    #[must_use]
    pub fn read(dir: &Path) -> Self {
        match crate::store::read_source(&crate::store::open(dir).meta_path()) {
            crate::store::SourceRead::Absent => Self::Absent,
            crate::store::SourceRead::Invalid(reason) => Self::Unreadable(reason),
            crate::store::SourceRead::Unreadable(_) => Self::Unreadable("unreadable".to_owned()),
            crate::store::SourceRead::Ready(bytes) => Self::from_bytes(&bytes),
        }
    }

    /// The parsed view of a regular meta's bytes.
    fn from_bytes(bytes: &[u8]) -> Self {
        let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(bytes));
        // EXACTLY ONE session_id row: first-wins on a duplicated identity would
        // let the option match one row while the roster and the events render
        // from a document that says two things.
        let uuid = match crate::meta::sole_value(bytes, "session_id") {
            Some(value) => crate::archive::canonical_uuid(&String::from_utf8_lossy(value)),
            None if names_key(bytes, "session_id") => {
                return Self::Unreadable("duplicate identity".to_owned());
            }
            None => String::new(),
        };
        Self::Parsed {
            uuid,
            actors: parsed
                .roster()
                .iter()
                .map(crate::meta::RosterEntry::reference)
                .collect(),
            // The SAME bytes, read once: the facts block never re-opens the
            // meta. `branch` has no typed accessor — no producer writes it —
            // so it is read raw, and a duplicated row says nothing.
            mode: parsed.mode().unwrap_or_default().to_owned(),
            origin: parsed.origin().unwrap_or_default().to_owned(),
            work_dir: parsed.work_dir().unwrap_or_default().to_owned(),
            branch: crate::meta::sole_value(bytes, "branch")
                .map(|value| value.strip_suffix(b"\r").unwrap_or(value))
                .map(|value| String::from_utf8_lossy(value).into_owned())
                .unwrap_or_default(),
            meta: Box::new(parsed),
        }
    }
}

/// Whether any well-formed `key=` row names `key`.
fn names_key(text: &[u8], key: &str) -> bool {
    let needle = format!("{key}=");
    text.split(|byte| *byte == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        line.starts_with(needle.as_bytes())
    })
}

/// One row of the root menu's state section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootRow {
    /// A declared state: selectable, and choosing it does nothing.
    Declaration(String),
    /// A source gap: drawn dim, unselectable.
    Gap(String),
}

/// The correlation verdict every record-derived menu row shares: `None` when
/// the live `@ae_session_uuid` option and the meta read from the clicked
/// session's state directory name the SAME incarnation, else the short reason.
/// The states, the facts and both sub-menus read this ONE verdict, so no
/// surface can render another incarnation's records while its sibling refuses.
/// `ae chat` reads it too, to withhold its own records from a session tmux
/// stamps with another incarnation's id.
pub(crate) fn correlation_gap(
    option: &crate::tmux::OptionReading,
    meta: &MetaSource,
) -> Option<String> {
    use crate::tmux::OptionReading;
    let uuid = match option {
        OptionReading::Set(value) => {
            let canonical = crate::archive::canonical_uuid(value);
            if canonical.is_empty() {
                return Some("session identity invalid".to_owned());
            }
            canonical
        }
        OptionReading::Vacant => {
            return Some("session identity not recorded".to_owned());
        }
        OptionReading::Unknown => {
            return Some("session identity unreadable".to_owned());
        }
    };
    match meta {
        MetaSource::Absent => Some("meta: missing".to_owned()),
        MetaSource::Unreadable(reason) => Some(format!(
            "meta: {}",
            crate::event_text::display_cell(reason, STATE_REASON_CELLS)
        )),
        MetaSource::Parsed {
            uuid: meta_uuid, ..
        } => {
            if meta_uuid.is_empty() {
                Some("meta: no identity".to_owned())
            } else if *meta_uuid != uuid {
                Some("meta: identity mismatch".to_owned())
            } else {
                None
            }
        }
    }
}

/// The state section of the root menu, from the sources as they were read.
///
/// Record-derived rows exist ONLY under a proven correlation: a nonempty
/// canonical UUID option and the same canonical UUID in the meta, read from the
/// state directory the click's session name addresses. Anything else renders a
/// truthful gap and never another incarnation's declarations.
#[must_use]
pub fn root_rows(
    option: &crate::tmux::OptionReading,
    meta: &MetaSource,
    events: &crate::store::SourceRead,
    now: crate::time::Timestamp,
) -> Vec<RootRow> {
    if let Some(reason) = correlation_gap(option, meta) {
        return vec![RootRow::Gap(format!("state: unavailable ({reason})"))];
    }
    // Proven: the meta names the clicked incarnation, so its roster is this
    // session's. The fallback is unreachable and fails closed.
    let MetaSource::Parsed { actors, .. } = meta else {
        return vec![RootRow::Gap(
            "state: unavailable (meta: identity mismatch)".to_owned(),
        )];
    };
    match events {
        crate::store::SourceRead::Invalid(reason)
        | crate::store::SourceRead::Unreadable(reason) => vec![RootRow::Gap(format!(
            "state: unreadable (events: {})",
            crate::event_text::display_cell(reason, STATE_REASON_CELLS)
        ))],
        crate::store::SourceRead::Absent => vec![RootRow::Gap("state: none declared".to_owned())],
        crate::store::SourceRead::Ready(bytes) => {
            let found =
                crate::state::latest_for_all(crate::event_text::complete_prefix(bytes), actors);
            if found.is_empty() {
                return vec![RootRow::Gap("state: none declared".to_owned())];
            }
            let mut rows: Vec<RootRow> = found
                .iter()
                .map(|(actor, latest)| RootRow::Declaration(declaration_label(actor, latest, now)))
                .collect();
            if rows.len() > STATE_ROWS_MAX {
                let dropped = rows.len() - STATE_ROWS_MAX;
                rows.truncate(STATE_ROWS_MAX);
                rows.push(RootRow::Gap(format!("+{dropped} more declarations")));
            }
            rows
        }
    }
}

/// The facts block: what the session IS, above its declared states.
///
/// Proven correlation only — a foreign meta's facts are another incarnation's,
/// and the states gap already says so. Every value is `display_cell`-clipped;
/// a missing fact prints `<name>: unrecorded`, never a guess. `source` exists
/// only for copy/worktree modes (a local session's origin is its own dir, not
/// a fact worth a row), and `branch` only when the meta records one.
#[must_use]
pub fn fact_rows(option: &crate::tmux::OptionReading, meta: &MetaSource) -> Vec<String> {
    if correlation_gap(option, meta).is_some() {
        return Vec::new();
    }
    let MetaSource::Parsed {
        mode,
        origin,
        work_dir,
        branch,
        ..
    } = meta
    else {
        return Vec::new();
    };
    let mut facts = launch_lines(mode, origin, work_dir);
    if !branch.is_empty() {
        facts.push(format!(
            "branch: {}",
            crate::event_text::display_cell(branch, FACT_VALUE_CELLS)
        ));
    }
    facts
}

/// The launch facts every surface spells: mode, dir and, for a copy or a
/// worktree, source — `unrecorded` for a value the document does not carry.
#[must_use]
pub fn launch_lines(mode: &str, origin: &str, work_dir: &str) -> Vec<String> {
    let mut facts = vec![
        format!("mode: {}", mode_cell(mode)),
        format!("dir: {}", fact_cell(work_dir)),
    ];
    if matches!(mode, "git" | "full" | "copy" | "worktree") {
        facts.push(format!("source: {}", fact_cell(origin)));
    }
    facts
}

/// One fact value: clipped, or `unrecorded` when the document says nothing.
fn fact_cell(value: &str) -> String {
    if value.is_empty() {
        return "unrecorded".to_owned();
    }
    crate::event_text::display_cell(value, FACT_VALUE_CELLS)
}

/// The mode word the facts block draws, in the CLI's vocabulary: the meta
/// records `local`/`git`/`full`, the human asked for `--local`/`--copy`/
/// `--worktree`. A recorded-but-foreign spelling shows the record, never a
/// guess.
fn mode_cell(mode: &str) -> String {
    match mode {
        "" => "unrecorded".to_owned(),
        "local" => "local".to_owned(),
        "git" | "worktree" => "worktree".to_owned(),
        "full" | "copy" => "copy".to_owned(),
        other => crate::event_text::display_cell(other, FACT_VALUE_CELLS),
    }
}

/// One dialog's source: ready bytes, or the named gap under the ONE verdict.
fn sub_ready<'a>(
    word: &str,
    source: &str,
    option: &crate::tmux::OptionReading,
    meta: &MetaSource,
    read: &'a crate::store::SourceRead,
) -> Result<&'a [u8], String> {
    if let Some(reason) = correlation_gap(option, meta) {
        return Err(format!("{word}: unavailable ({reason})"));
    }
    match read {
        crate::store::SourceRead::Invalid(reason)
        | crate::store::SourceRead::Unreadable(reason) => Err(format!(
            "{word}: unreadable ({source}: {})",
            crate::event_text::display_cell(reason, STATE_REASON_CELLS)
        )),
        crate::store::SourceRead::Absent => Err(format!("{word}: none")),
        crate::store::SourceRead::Ready(bytes) => Ok(bytes),
    }
}

/// An ae housekeeping actor: the dialog is for humans and agents, not restarts.
fn is_housekeeping_actor(actor: &[u8]) -> bool {
    actor.starts_with(b"ae:")
}

/// The newest [`ACTIVITY_ROWS_MAX`] [`ACTIVITY_KINDS`] records as raw cells —
/// age, actor, kind, text — newest first.
#[must_use]
pub fn activity_cells(
    option: &crate::tmux::OptionReading,
    meta: &MetaSource,
    events: &crate::store::SourceRead,
    now: crate::time::Timestamp,
) -> Vec<CellRow> {
    let bytes = match sub_ready("activity", "events", option, meta, events) {
        Ok(bytes) => bytes,
        Err(gap) => return vec![CellRow::Gap(gap)],
    };
    let stream = crate::event_text::reversed(crate::event_text::complete_prefix(bytes));
    let mut rows: Vec<CellRow> = Vec::new();
    for line in crate::event_text::read_lines(&stream) {
        if rows.len() >= ACTIVITY_ROWS_MAX {
            break;
        }
        let Some(line) = crate::event_text::event_line(line) else {
            continue;
        };
        let action = crate::event_text::extract(line, "action");
        let Some(kind) = ACTIVITY_KINDS
            .iter()
            .find(|kind| kind.as_bytes() == action.as_slice())
        else {
            continue;
        };
        let f = |key| crate::event_text::extract(line, key);
        let (actor, target, reference, summary, ts) =
            (f("actor"), f("target"), f("ref"), f("summary"), f("ts"));
        if matches!(*kind, "watchdog-start" | "watchdog-stop")
            && is_housekeeping_actor(actor.as_slice())
        {
            continue;
        }
        rows.push(CellRow::Cells(activity_cells_for(
            kind, &actor, &target, &reference, &summary, &ts, now,
        )));
    }
    if rows.is_empty() {
        rows.push(CellRow::Gap("activity: none".to_owned()));
    }
    rows
}

/// One activity row's cells: age, actor, kind, text. Parts sanitize first and
/// join after, so the dialog's own `—` joiner survives the projection.
fn activity_cells_for(
    kind: &str,
    actor: &[u8],
    target: &[u8],
    reference: &[u8],
    summary: &[u8],
    ts: &[u8],
    now: crate::time::Timestamp,
) -> Vec<String> {
    let sanitize =
        |bytes: &[u8]| crate::event_text::sanitize_menu_text(&String::from_utf8_lossy(bytes));
    let age = crate::brief::age(
        crate::time::Timestamp::parse(&String::from_utf8_lossy(ts))
            .map(|stamp| stamp.seconds_until(now)),
    );
    let actor = sanitize(actor);
    if kind == "state" {
        let mut text = sanitize(reference);
        let reason = sanitize(summary);
        if !reason.is_empty() {
            text.push_str(" — ");
            text.push_str(&reason);
        }
        return vec![age, actor, kind.to_owned(), text];
    }
    let mut detail = [target, reference]
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| sanitize(part))
        .collect::<Vec<_>>()
        .join(" ");
    if !summary.is_empty() {
        if !detail.is_empty() {
            detail.push_str(" — ");
        }
        detail.push_str(&sanitize(summary));
    }
    vec![age, actor, kind.to_owned(), detail]
}

/// Brief's latest record per topic — [`crate::brief::topic_lines`] owns that
/// rule — as raw cells (age, topic, text), newest first, at most
/// [`MEMO_ROWS_MAX`].
#[must_use]
pub fn memo_cells(
    option: &crate::tmux::OptionReading,
    meta: &MetaSource,
    memo: &crate::store::SourceRead,
    now: crate::time::Timestamp,
) -> Vec<CellRow> {
    let bytes = match sub_ready("memos", "memo", option, meta, memo) {
        Ok(bytes) => bytes,
        Err(gap) => return vec![CellRow::Gap(gap)],
    };
    let rows: Vec<CellRow> = crate::brief::topic_lines(bytes, now, None)
        .iter()
        .take(MEMO_ROWS_MAX)
        .map(|line| {
            CellRow::Cells(vec![
                crate::brief::age(line.age_secs),
                crate::event_text::sanitize_menu_text(&line.topic),
                crate::event_text::sanitize_menu_text(&line.text),
            ])
        })
        .collect();
    if rows.is_empty() {
        return vec![CellRow::Gap("memos: none".to_owned())];
    }
    rows
}

/// One Board dialog's rows: turns as raw cells — the dropped-lines marker
/// stays its own cell so the renderer can reserve its room through the
/// FINAL width — plus the coverage gaps above them and the summary that
/// replaces the gaps when they alone overflow.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BoardRows {
    /// One turn each, newest first: age, seat (`name`, or `name prior n`
    /// for a predecessor generation), the sanitized first line, and the
    /// dropped-lines marker or empty.
    pub turns: Vec<Vec<String>>,
    /// Coverage and hidden notes in board order, drawn above the turns.
    pub gaps: Vec<String>,
    /// The summary replacing `gaps` when they alone overflow: `Some` only
    /// when the gaps are droppable coverage notes, never for `board: none`
    /// or an unavailable board.
    pub summary: Option<String>,
}

/// The clicked session's newest [`BOARD_ROWS_MAX`] human turns, newest
/// first, through the board's own read: `observe` applies `hidden` and
/// `collect`, so this function never filters and never sorts — the `.rev()`
/// is a direction, not a second order. Proven correlation only, like every
/// record-derived surface. The correlated snapshot is supplied to the owner,
/// which reads exactly it — no second meta read, no reread window. The read
/// writes nothing into the session, with one shared-reader exception (the
/// opencode transient export) ruled in `docs/reference/commands.md`.
#[must_use]
pub fn board_cells(
    session: &str,
    dir: &Path,
    home: Option<&Path>,
    option: &crate::tmux::OptionReading,
    meta: &MetaSource,
    now: crate::time::Timestamp,
) -> BoardRows {
    if let Some(reason) = correlation_gap(option, meta) {
        return BoardRows {
            turns: Vec::new(),
            gaps: vec![format!("board: unavailable ({reason})")],
            summary: None,
        };
    }
    let input = crate::usage::SessionInput {
        name: session.to_owned(),
        path: dir.to_owned(),
    };
    let inputs = crate::board::Inputs {
        home,
        sessions: &[input],
        replies: crate::board::Replies::Off,
    };
    let MetaSource::Parsed { meta: held, .. } = meta else {
        let reason = correlation_gap(option, meta).unwrap_or_else(|| "meta: unreadable".to_owned());
        return BoardRows {
            turns: Vec::new(),
            gaps: vec![format!("board: unavailable ({reason})")],
            summary: None,
        };
    };
    let observation = crate::board::observe_with_meta(
        &inputs,
        None,
        Some(&crate::board::SuppliedMeta {
            path: dir,
            meta: held,
        }),
    );
    let mut turns = Vec::new();
    for row in observation.rows.iter().rev().take(BOARD_ROWS_MAX) {
        turns.push(board_turn_cells(session, row, now));
    }
    let mut gaps: Vec<String> = observation
        .coverage
        .iter()
        .map(|item| {
            format!(
                "coverage incomplete: {} - {}",
                crate::event_text::display_cell(&item.actor, BOARD_GAP_ACTOR_CELLS),
                crate::event_text::display_cell(&item.reason, BOARD_GAP_REASON_CELLS)
            )
        })
        .collect();
    gaps.extend(observation.hidden.iter().map(|item| {
        format!(
            "hidden: {} - {} ae-injected turns",
            crate::event_text::display_cell(&item.actor, BOARD_GAP_ACTOR_CELLS),
            item.count
        )
    }));
    if turns.is_empty() && gaps.is_empty() {
        return BoardRows {
            turns,
            gaps: vec!["board: none".to_owned()],
            summary: None,
        };
    }
    let summary =
        (!gaps.is_empty()).then(|| format!("coverage: +{} notes (partial board)", gaps.len()));
    BoardRows {
        turns,
        gaps,
        summary,
    }
}

/// One board turn's raw cells: age, seat, sanitized first line, marker. The
/// seat drops the `session:` prefix the board's actor carries — this dialog
/// reads one session, so the prefix is noise — and a predecessor generation
/// shows as `seat prior n`, ASCII throughout: a fixed column may not carry
/// multibyte the byte budget never counted.
fn board_turn_cells(
    session: &str,
    row: &crate::board::Row,
    now: crate::time::Timestamp,
) -> Vec<String> {
    let age = crate::brief::age(Some(
        crate::time::Timestamp::from_epoch(row.ts.div_euclid(1_000_000)).seconds_until(now),
    ));
    let prefix = format!("{session}:");
    let seat = row.actor.strip_prefix(&prefix).unwrap_or(&row.actor);
    let seat = crate::event_text::sanitize_menu_text(seat);
    // A predecessor keeps its suffix whole: the name clips to the room the
    // suffix leaves inside the seat cap, so `prior n` survives every
    // client — and any reserved cell still fits the cap, so the shared
    // column clip can never take the suffix back.
    let seat = if row.generation > 0 {
        let suffix = format!(" prior {}", row.generation);
        let room = BOARD_SEAT_CELLS.saturating_sub(crate::orchestrator::terminal_cells(&suffix));
        format!(
            "{}{suffix}",
            crate::event_text::clip_to_width(&seat, room, crate::event_text::Cut::TrailingEllipsis)
        )
    } else {
        seat
    };
    let mut lines = row.body.lines();
    let first = crate::event_text::sanitize_menu_text(lines.next().unwrap_or_default());
    let dropped = lines.count();
    let marker = if dropped > 0 {
        format!("… +{dropped} lines")
    } else {
        String::new()
    };
    vec![age, seat, first, marker]
}

/// Pad `text` to `width` terminal cells; `right` pads on the left (the age
/// column), otherwise on the right. Clipping happened before this.
fn pad_column(text: &str, width: usize, right: bool) -> String {
    let mut out = text.to_owned();
    while crate::orchestrator::terminal_cells(&out) < width {
        if right {
            out.insert(0, ' ');
        } else {
            out.push(' ');
        }
    }
    out
}

/// The shared widths of the survivors' fixed columns: the widest drawn value
/// in cells, capped — `fixed_caps` covers every column but the last, which is
/// text on a budget. A column empty in every row reads 0 and the join skips
/// it, so it takes no width and no separator.
fn fixed_widths(rows: &[&Vec<String>], fixed_caps: &[usize]) -> Vec<usize> {
    fixed_caps
        .iter()
        .enumerate()
        .map(|(index, cap)| {
            let drawn = rows
                .iter()
                .map(|row| {
                    row.get(index)
                        .map_or(0, |cell| crate::orchestrator::terminal_cells(cell))
                })
                .max()
                .unwrap_or(0);
            drawn.min(*cap)
        })
        .collect()
}

/// Worst-row bytes per fixed column at `fixed` widths: cells are sanitized
/// ASCII so bytes equal cells, plus 2 when some row clips the column (the
/// `…`); padding adds plain spaces. A zero width contributes nothing — the
/// column is dropped from the join, not drawn empty.
fn fixed_bytes(cells: &[&Vec<String>], fixed: &[usize]) -> Vec<usize> {
    fixed
        .iter()
        .enumerate()
        .map(|(index, width)| {
            if *width == 0 {
                return 0;
            }
            let clips = cells.iter().any(|row| {
                row.get(index)
                    .is_some_and(|cell| crate::orchestrator::terminal_cells(cell) > *width)
            });
            *width + usize::from(clips) * 2
        })
        .collect()
}

/// Text width in CELLS such that every row's padded text field fits tmux's
/// byte allowance: a menu item is trimmed when its strlen BYTES exceed the
/// client width minus 4, and tmux's trim keeps the TAIL — an over-wide label
/// loses its age first and gains a `>`. Cells alone cannot budget this: the
/// text carries the product's own multibyte joiners (`—`) and the cutter's
/// `…`, and the text cap can clip an otherwise fitting value — so the width
/// shrinks from the drawn head until the actual clipped bytes of EVERY row,
/// padding included, fit the room. Below 4 bytes even a lone `…` is noise,
/// so the column drops out of the join by the empty rule instead of
/// inventing a second degrade rule.
fn text_cells(client_width: usize, fixed: &[usize], texts: &[&str]) -> usize {
    const BORDERS: usize = 4;
    let kept: Vec<usize> = fixed.iter().copied().filter(|bytes| *bytes > 0).collect();
    let room = client_width
        .saturating_sub(BORDERS)
        .saturating_sub(kept.iter().sum::<usize>())
        .saturating_sub(DIALOG_COLUMN_SEP.len() * kept.len());
    let drawn = texts
        .iter()
        .map(|text| text.chars().count())
        .max()
        .unwrap_or(0);
    if drawn == 0 || room < 4 {
        return 0;
    }
    let mut width = drawn.min(DIALOG_TEXT_CELLS_MAX);
    while width > 0
        && texts
            .iter()
            .any(|text| padded_text_bytes(text, width) > room)
    {
        width -= 1;
    }
    width
}

/// One text cell's padded field BYTES at `width` cells: clipped through the
/// one cutter, then space-padded to the width. Padding is one byte per cell
/// but the clipped head keeps its multibyte owned glyphs, so bytes and cells
/// part ways exactly here.
fn padded_text_bytes(text: &str, width: usize) -> usize {
    let clipped =
        crate::event_text::clip_to_width(text, width, crate::event_text::Cut::TrailingEllipsis);
    clipped.len() + width.saturating_sub(crate::orchestrator::terminal_cells(&clipped))
}

/// The shared fixed widths of the drawn rows' fixed columns at `fixed_caps`:
/// the widest drawn value per column capped, age held at 2 cells (a lone
/// `-` would read as tmux's dim marker, not text), then whole columns
/// omitted age-first while the fixed part alone overflows tmux's byte
/// budget. Both aligned renderers share this: one omission order, never two.
fn resolve_fixed_widths(
    cells: &[&Vec<String>],
    fixed_caps: &[usize],
    client_width: usize,
) -> Vec<usize> {
    let mut fixed = fixed_widths(cells, fixed_caps);
    // The age column never narrows below 2: a lone `-` (unknown age) would
    // start the label and tmux would take it for its dim marker, not text.
    if let Some(age) = fixed.first_mut() {
        *age = (*age).max(2);
    }
    // Omit whole fixed columns, age first, while the fixed part alone
    // overflows tmux's byte budget: a complete age or none at all, never a
    // truncated number.
    let allow = client_width.saturating_sub(4);
    let mut omit = Vec::new();
    if !fixed.is_empty() {
        omit.push(0);
        omit.extend((1..fixed.len()).rev());
    }
    for index in omit {
        let bytes = fixed_bytes(cells, &fixed);
        let kept = bytes.iter().filter(|bytes| **bytes > 0).count();
        let total = bytes.iter().sum::<usize>() + DIALOG_COLUMN_SEP.len() * kept.saturating_sub(1);
        if total <= allow {
            break;
        }
        fixed[index] = 0;
    }
    fixed
}

/// The live `@ae_session_uuid` of `session` on `server`: the one read of the
/// identity half of the incarnation proof, for the tmux menu and the app's
/// card dialogs alike.
#[must_use]
pub fn live_identity(server: &ServerId, session: &str) -> crate::tmux::OptionReading {
    crate::transport::observe_option_reading(server, session, crate::theme::SESSION_ID_OPTION)
}

/// Whether the live identity option and the meta read from the state
/// directory name ONE incarnation — the only state under which the session's
/// event container or memo file may be read at all.
#[must_use]
pub fn correlated(option: &crate::tmux::OptionReading, meta: &MetaSource) -> bool {
    matches!(
        (option, meta),
        (
            crate::tmux::OptionReading::Set(value),
            MetaSource::Parsed { uuid, .. }
        ) if crate::archive::canonical_uuid(value) == *uuid && !uuid.is_empty()
    )
}

/// Aligned labels for the survivors: fixed columns clipped to their shared
/// widths through the one cutter, text to its client budget, gaps as-is,
/// present columns joined with [`DIALOG_COLUMN_SEP`].
///
/// The labels are the tmux dialog's own: `ae app` draws a dialog's rows
/// through this one renderer at its window's width, so the two surfaces
/// cannot align the same fold differently.
#[must_use]
pub fn aligned_lines(
    survivors: &[CellRow],
    fixed_caps: &[usize],
    client_width: usize,
) -> Vec<String> {
    render_survivors(survivors, fixed_caps, client_width)
}

/// [`aligned_lines`]' renderer.
fn render_survivors(
    survivors: &[CellRow],
    fixed_caps: &[usize],
    client_width: usize,
) -> Vec<String> {
    let text_at = fixed_caps.len();
    let cells: Vec<&Vec<String>> = survivors
        .iter()
        .filter_map(|row| match row {
            CellRow::Cells(cells) => Some(cells),
            CellRow::Gap(_) => None,
        })
        .collect();
    let fixed = resolve_fixed_widths(&cells, fixed_caps, client_width);
    let bytes = fixed_bytes(&cells, &fixed);
    let texts: Vec<&str> = cells
        .iter()
        .filter_map(|row| row.get(text_at).map(String::as_str))
        .collect();
    let text_drawn = text_cells(client_width, &bytes, &texts);
    survivors
        .iter()
        .map(|row| match row {
            CellRow::Gap(label) => label.clone(),
            CellRow::Cells(row) => row
                .iter()
                .enumerate()
                .filter_map(|(index, cell)| {
                    let width = if index == text_at {
                        text_drawn
                    } else {
                        fixed.get(index).copied().unwrap_or(0)
                    };
                    if width == 0 {
                        return None;
                    }
                    let clipped = crate::event_text::clip_to_width(
                        cell,
                        width,
                        crate::event_text::Cut::TrailingEllipsis,
                    );
                    Some(pad_column(&clipped, width, index == 0))
                })
                .collect::<Vec<_>>()
                .join(DIALOG_COLUMN_SEP),
        })
        .collect()
}

/// One declaration as a root row: `<actor> state: <value> — <reason> (<age>)`,
/// with the reason omitted when the declaration carries none and every piece
/// projected through [`crate::event_text::display_cell`]. The actor is the
/// roster identity that declared it, so two actors' states cannot collapse
/// into indistinguishable rows.
fn declaration_label(
    actor: &str,
    latest: &crate::state::Latest,
    now: crate::time::Timestamp,
) -> String {
    let actor = crate::event_text::display_cell(actor, STATE_ACTOR_CELLS);
    let value =
        crate::event_text::display_cell(&String::from_utf8_lossy(&latest.value), STATE_VALUE_CELLS);
    let reason = crate::event_text::display_cell(
        &String::from_utf8_lossy(&latest.reason),
        STATE_REASON_CELLS,
    );
    let age = crate::brief::age(
        crate::time::Timestamp::parse(&String::from_utf8_lossy(&latest.ts))
            .map(|ts| ts.seconds_until(now)),
    );
    let mut label = format!("{actor} state: {value}");
    if !reason.is_empty() {
        label.push_str(" — ");
        label.push_str(&reason);
    }
    let _ = std::fmt::Write::write_fmt(&mut label, format_args!(" ({age})"));
    label
}

/// One row as a tmux item: declarations are selectable no-ops, gaps are dim.
fn root_row_item(row: &RootRow) -> crate::tmux::MenuItem {
    match row {
        RootRow::Declaration(label) => crate::tmux::MenuItem {
            label: label.clone(),
            key: String::new(),
            action: crate::tmux::MenuAction::Run(String::new()),
        },
        RootRow::Gap(label) => crate::tmux::MenuItem {
            label: label.clone(),
            key: String::new(),
            action: crate::tmux::MenuAction::Disabled,
        },
    }
}

fn root_separator() -> crate::tmux::MenuItem {
    crate::tmux::MenuItem {
        label: String::new(),
        key: String::new(),
        action: crate::tmux::MenuAction::Disabled,
    }
}

/// The Flip row. The action word is the SAME constant the binding's native
/// draw uses, passed verbatim: `display-menu` expands an item command when the
/// menu opens, so the doubled hashes stay doubled exactly once.
fn root_flip_item() -> crate::tmux::MenuItem {
    crate::tmux::MenuItem {
        label: FLIP_ROW_LABEL.to_owned(),
        key: FLIP_ROW_KEY.to_owned(),
        action: crate::tmux::MenuAction::Run(crate::tmux::MOUSE_DOWN_STATUS_MENU_ACTION.to_owned()),
    }
}

fn root_stop_item(stop: &str) -> crate::tmux::MenuItem {
    crate::tmux::MenuItem {
        label: STOP_ROW_LABEL.to_owned(),
        key: "s".to_owned(),
        action: crate::tmux::MenuAction::Run(stop.to_owned()),
    }
}

fn root_end_item(end: &str) -> crate::tmux::MenuItem {
    crate::tmux::MenuItem {
        label: END_ROW_LABEL.to_owned(),
        key: "e".to_owned(),
        action: crate::tmux::MenuAction::Run(end.to_owned()),
    }
}

/// The commands the root's destructive group runs: each `Some` becomes a row.
/// A client with no launcher has neither, and the native draw keeps its Flip row
/// alone.
#[derive(Debug, Clone, Copy, Default)]
pub struct Destructive<'a> {
    pub stop: Option<&'a str>,
    pub end: Option<&'a str>,
}

/// The destructive group: one rule, then Stop and End together, so the rows
/// that stop or retire a session sit apart from every safe row above them.
fn destructive_items(destructive: Destructive<'_>) -> Vec<crate::tmux::MenuItem> {
    if destructive.stop.is_none() && destructive.end.is_none() {
        return Vec::new();
    }
    let mut items = vec![root_separator()];
    items.extend(destructive.stop.map(root_stop_item));
    items.extend(destructive.end.map(root_end_item));
    items
}

/// The full root: every status row, then the action floor.
#[must_use]
pub fn root_menu(
    session: &str,
    rows: &[RootRow],
    destructive: Destructive<'_>,
) -> crate::tmux::Menu {
    root_menu_full(session, &[], rows, None, None, None, destructive)
}

/// The full root: facts, states, the three dialog rows, then the action floor.
#[must_use]
pub fn root_menu_full(
    session: &str,
    facts: &[String],
    rows: &[RootRow],
    activity: Option<&str>,
    memos: Option<&str>,
    board: Option<&str>,
    destructive: Destructive<'_>,
) -> crate::tmux::Menu {
    let mut items: Vec<crate::tmux::MenuItem> = Vec::new();
    if !facts.is_empty() {
        items.extend(facts.iter().map(|fact| crate::tmux::MenuItem {
            label: fact.clone(),
            key: String::new(),
            action: crate::tmux::MenuAction::Disabled,
        }));
        items.push(root_separator());
    }
    items.extend(rows.iter().map(root_row_item));
    items.push(root_separator());
    for (label, key, command) in [
        ("Activity…", "a", activity),
        ("Memos…", "m", memos),
        ("Board…", "b", board),
    ] {
        if let Some(command) = command {
            items.push(crate::tmux::MenuItem {
                label: label.to_owned(),
                key: key.to_owned(),
                action: crate::tmux::MenuAction::Run(command.to_owned()),
            });
        }
    }
    if activity.is_some() || memos.is_some() || board.is_some() {
        items.push(root_separator());
    }
    items.push(root_flip_item());
    items.extend(destructive_items(destructive));
    crate::tmux::Menu {
        title: session.to_owned(),
        title_style: String::new(),
        items,
    }
}

/// The degraded root: ONE status row, Flip and the destructive group.
#[must_use]
pub fn status_only_menu(
    session: &str,
    row: &RootRow,
    destructive: Destructive<'_>,
) -> crate::tmux::Menu {
    let mut items = vec![root_row_item(row), root_separator(), root_flip_item()];
    items.extend(destructive_items(destructive));
    crate::tmux::Menu {
        title: session.to_owned(),
        title_style: String::new(),
        items,
    }
}

/// The action floor: Flip and the destructive group, no status row. It keeps
/// Stop and End together below their rule on every client that has room for
/// four rows.
#[must_use]
pub fn floor_menu(session: &str, destructive: Destructive<'_>) -> crate::tmux::Menu {
    let mut items = vec![root_flip_item()];
    items.extend(destructive_items(destructive));
    crate::tmux::Menu {
        title: session.to_owned(),
        title_style: String::new(),
        items,
    }
}

/// Today's exact base menu: the title, Flip and Stop, nothing else. It is the
/// last rung, drawn only on a client too small for [`floor_menu`]: End and its
/// rule are the two rows that give way there, and Stop stays. Below it tmux
/// trims the way it always has; the root never refuses once the clicker is
/// proven.
#[must_use]
pub fn minimum_floor_menu(session: &str, stop: Option<&str>) -> crate::tmux::Menu {
    let mut items = vec![root_flip_item()];
    if let Some(stop) = stop {
        items.push(root_stop_item(stop));
    }
    crate::tmux::Menu {
        title: session.to_owned(),
        title_style: String::new(),
        items,
    }
}

/// The dialog Close row: keyed, running nothing.
fn close_item() -> crate::tmux::MenuItem {
    crate::tmux::MenuItem {
        label: "Close".to_owned(),
        key: "c".to_owned(),
        action: crate::tmux::MenuAction::Run(String::new()),
    }
}

/// Shrink `total` rows to what fits, newest kept: the dialog ladder. `build`
/// draws the menu for a kept count; the loop drops the oldest until title,
/// rows, separator and Close fit, and never refuses — one row always draws.
fn fit_dialog(
    client_width: usize,
    client_height: usize,
    total: usize,
    build: &mut dyn FnMut(usize) -> crate::tmux::Menu,
) -> crate::tmux::Menu {
    let mut kept = total;
    loop {
        let menu = build(kept);
        let (columns, lines) = menu_budget(&menu);
        if (client_width >= columns && client_height >= lines) || kept <= 1 {
            return menu;
        }
        kept -= 1;
    }
}

/// One dialog (quota shape, no Back) against the FINAL live dimensions,
/// dropping the OLDEST rows until it fits; the newest row always survives.
#[must_use]
pub fn select_dialog(
    title: &str,
    rows: &[RootRow],
    client_width: usize,
    client_height: usize,
) -> crate::tmux::Menu {
    fit_dialog(client_width, client_height, rows.len(), &mut |kept| {
        let mut items: Vec<crate::tmux::MenuItem> =
            rows[..kept].iter().map(root_row_item).collect();
        items.push(root_separator());
        items.push(close_item());
        crate::tmux::Menu {
            title: title.to_owned(),
            title_style: String::new(),
            items,
        }
    })
}

/// One ALIGNED dialog against the final live dimensions: drop the oldest for
/// height, then align over the survivors — shared fixed widths clipped to
/// `fixed_caps`, text on the client's remaining budget — gaps as-is. The
/// newest row always survives.
#[must_use]
pub fn select_aligned_dialog(
    title: &str,
    rows: &[CellRow],
    fixed_caps: &[usize],
    client_width: usize,
    client_height: usize,
) -> crate::tmux::Menu {
    fit_dialog(client_width, client_height, rows.len(), &mut |kept| {
        let survivors = &rows[..kept];
        let labels = render_survivors(survivors, fixed_caps, client_width);
        let mut items: Vec<crate::tmux::MenuItem> = survivors
            .iter()
            .zip(labels.iter())
            .map(|(row, label)| crate::tmux::MenuItem {
                label: label.clone(),
                key: String::new(),
                action: match row {
                    CellRow::Gap(_) => crate::tmux::MenuAction::Disabled,
                    CellRow::Cells(_) => crate::tmux::MenuAction::Run(String::new()),
                },
            })
            .collect();
        items.push(root_separator());
        items.push(close_item());
        crate::tmux::Menu {
            title: title.to_owned(),
            title_style: String::new(),
            items,
        }
    })
}

/// Reselect the root against the FINAL live client dimensions: full, then
/// facts-dropped, then rows-dropped, then status-only, then the action floor
/// (Flip and the destructive group), then today's minimum floor (Flip and
/// Stop). Every rung down to the action floor keeps Stop and End together below
/// their rule; only a client too small for four rows loses End. Facts go FIRST,
/// then the three dialog rows. A build-dimension fit proves nothing about the
/// client the draw reaches.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the root reselect signature: facts, rows, three dialog commands, the destructive group, dims — threaded whole, never partial"
)]
pub fn select_root(
    session: &str,
    facts: &[String],
    rows: &[RootRow],
    activity: Option<&str>,
    memos: Option<&str>,
    board: Option<&str>,
    destructive: Destructive<'_>,
    dims: (usize, usize),
) -> crate::tmux::Menu {
    for menu in [
        root_menu_full(session, facts, rows, activity, memos, board, destructive),
        root_menu_full(session, &[], rows, activity, memos, board, destructive),
        // Rows-dropped IS today's full root, byte for byte.
        root_menu(session, rows, destructive),
    ] {
        let (columns, lines) = menu_budget(&menu);
        if dims.0 >= columns && dims.1 >= lines {
            return menu;
        }
    }
    if let Some(first) = rows.first() {
        let degraded = status_only_menu(session, first, destructive);
        let (columns, lines) = menu_budget(&degraded);
        if dims.0 >= columns && dims.1 >= lines {
            return degraded;
        }
    }
    // The action floor keeps the whole destructive group. With no End to
    // keep it would only add a rule to today's base menu, so it is skipped.
    if destructive.end.is_some() {
        let floor = floor_menu(session, destructive);
        let (columns, lines) = menu_budget(&floor);
        if dims.0 >= columns && dims.1 >= lines {
            return floor;
        }
    }
    minimum_floor_menu(session, destructive.stop)
}

/// One preview at its FINAL width: the first line plus the dropped-lines
/// marker, the marker's room RESERVED before the head is cut through the
/// one cutter — never composed and then clipped away. The head always ends
/// in the ONE `…`: a fitting head gains it explicitly, a clipped head
/// carries the cutter's own — so the count reads `… +k lines` either way
/// and exactly one multibyte mark ever enters the byte budget. A
/// width-clipped one-liner ends in the cutter's `…` alone and never claims
/// dropped lines. When the count cannot survive whole, a bare width mark —
/// never a partial count, which would state a wrong number.
fn compose_preview(first: &str, marker: &str, width: usize) -> String {
    use crate::event_text::{Cut, clip_to_width};
    if marker.is_empty() {
        return clip_to_width(first, width, Cut::TrailingEllipsis);
    }
    let tail = marker.strip_prefix('…').unwrap_or(marker);
    let tail_cells = crate::orchestrator::terminal_cells(tail);
    if tail_cells + 1 > width {
        return clip_to_width("…", width, Cut::TrailingEllipsis);
    }
    let room = width - tail_cells - 1;
    let mut head = clip_to_width(first, room + 1, Cut::TrailingEllipsis);
    if !head.ends_with('…') {
        // No mark yet: a full head trades its last cell for the one the
        // count needs, a short head simply gains it.
        if crate::orchestrator::terminal_cells(&head) > room {
            head.pop();
        }
        head.push('…');
    }
    format!("{head}{tail}")
}

/// Aligned labels for one Board build: gaps as-is above, turns with fixed
/// columns clipped to their shared widths and the preview composed at the
/// client's text budget with its marker room reserved. The budget measures
/// the joined first-plus-marker text, so the marker's own multibyte mark is
/// already inside the bytes the fit allows.
fn render_board_labels(
    turns: &[Vec<String>],
    gaps: &[String],
    fixed_caps: &[usize],
    client_width: usize,
) -> Vec<String> {
    let cells: Vec<&Vec<String>> = turns.iter().collect();
    let fixed = resolve_fixed_widths(&cells, fixed_caps, client_width);
    let bytes = fixed_bytes(&cells, &fixed);
    let joined: Vec<String> = turns
        .iter()
        .map(|turn| {
            let first = turn.get(2).map(String::as_str).unwrap_or_default();
            let marker = turn.get(3).map(String::as_str).unwrap_or_default();
            if marker.is_empty() {
                first.to_owned()
            } else {
                format!("{first} {marker}")
            }
        })
        .collect();
    let texts: Vec<&str> = joined.iter().map(String::as_str).collect();
    let text_drawn = text_cells(client_width, &bytes, &texts);
    let mut labels: Vec<String> = gaps.to_vec();
    labels.extend(turns.iter().map(|turn| {
        let mut parts: Vec<String> = turn
            .iter()
            .take(fixed_caps.len())
            .enumerate()
            .filter_map(|(index, cell)| {
                let width = fixed.get(index).copied().unwrap_or(0);
                if width == 0 {
                    return None;
                }
                let clipped = crate::event_text::clip_to_width(
                    cell,
                    width,
                    crate::event_text::Cut::TrailingEllipsis,
                );
                Some(pad_column(&clipped, width, index == 0))
            })
            .collect();
        if text_drawn > 0 {
            let first = turn.get(2).map(String::as_str).unwrap_or_default();
            let marker = turn.get(3).map(String::as_str).unwrap_or_default();
            parts.push(pad_column(
                &compose_preview(first, marker, text_drawn),
                text_drawn,
                false,
            ));
        }
        parts.join(DIALOG_COLUMN_SEP)
    }));
    labels
}

/// One Board build: gap rows dim, turn rows selectable no-ops, then the
/// separator and Close.
fn board_menu(
    title: &str,
    turns: &[Vec<String>],
    gaps: &[String],
    fixed_caps: &[usize],
    client_width: usize,
) -> crate::tmux::Menu {
    let labels = render_board_labels(turns, gaps, fixed_caps, client_width);
    let mut items: Vec<crate::tmux::MenuItem> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| crate::tmux::MenuItem {
            label: label.clone(),
            key: String::new(),
            action: if index < gaps.len() {
                crate::tmux::MenuAction::Disabled
            } else {
                crate::tmux::MenuAction::Run(String::new())
            },
        })
        .collect();
    items.push(root_separator());
    items.push(close_item());
    crate::tmux::Menu {
        title: title.to_owned(),
        title_style: String::new(),
        items,
    }
}

/// One Board dialog against the final live dimensions: coverage gaps first,
/// then turns newest first; the ladder drops the OLDEST turns until it fits,
/// and only when the gaps alone overflow do they yield to the summary with
/// its count — the drawn menu never implies completeness. A turn-less
/// dialog keeps its gaps; a gap-less one keeps its newest turn. The
/// minimum supported draw geometry is 60 columns by 6 rows — one content
/// row, the separator and Close, plus the title, borders and status the
/// budget counts. Below it the smallest build is returned anyway and
/// rendering is unsupported: tmux may trim or refuse, with no trim/draw
/// guarantee — never a refusal from the model, and never a claim that
/// the too-small client drew.
#[must_use]
pub fn select_board_dialog(
    title: &str,
    board: &BoardRows,
    fixed_caps: &[usize],
    client_width: usize,
    client_height: usize,
) -> crate::tmux::Menu {
    let fits = |menu: &crate::tmux::Menu| {
        let (columns, lines) = menu_budget(menu);
        client_width >= columns && client_height >= lines
    };
    let n_turns = board.turns.len();
    let floor_kept = usize::from(board.gaps.is_empty());
    for kept in (floor_kept..=n_turns).rev() {
        let menu = board_menu(
            title,
            &board.turns[..kept],
            &board.gaps,
            fixed_caps,
            client_width,
        );
        if fits(&menu) {
            return menu;
        }
    }
    if let Some(summary) = board.summary.as_ref() {
        let gaps = std::slice::from_ref(summary);
        for kept in (0..=n_turns).rev() {
            let menu = board_menu(title, &board.turns[..kept], gaps, fixed_caps, client_width);
            if fits(&menu) {
                return menu;
            }
        }
        return board_menu(title, &[], gaps, fixed_caps, client_width);
    }
    if board.gaps.is_empty() {
        let kept = usize::from(!board.turns.is_empty());
        return board_menu(
            title,
            &board.turns[..kept],
            &board.gaps,
            fixed_caps,
            client_width,
        );
    }
    board_menu(title, &[], &board.gaps, fixed_caps, client_width)
}

/// One row's re-exec argv: the launcher, the step words, the same seven
/// captured facts one quoted word each — and never a `--uuid`.
fn row_command(captured: &Captured, launcher: &[String], step: &[&str]) -> String {
    let mut argv = launcher.to_vec();
    argv.push(crate::cli::SESSION_MENU.to_owned());
    argv.extend(step.iter().map(|word| (*word).to_owned()));
    for (flag, value) in [
        ("--client", &captured.client),
        ("--client-pid", &captured.client_pid),
        ("--session", &captured.session),
        ("--session-id", &captured.session_id),
        ("--pane", &captured.pane),
        ("--server-pid", &captured.server_pid),
        ("--server-start", &captured.server_start),
    ] {
        argv.push(flag.to_owned());
        argv.push(value.clone());
    }
    crate::tmux::menu_run_shell_command(&argv)
}

/// Everything the root draw reads BEFORE the one clicker proof.
///
/// The type is the ordering: once this value exists, no source is read again.
/// The single [`prove_clicker`] follows, and the fit and the draw use the
/// dimensions THAT proof returned — never a snapshot taken before the reads,
/// so a resize during a 1.6 MB scan can only shrink the menu, not trim it.
struct ShowSources {
    server: ServerId,
    facts: Vec<String>,
    rows: Vec<RootRow>,
    dialog: Vec<CellRow>,
    board: BoardRows,
    stop: Option<String>,
    end: Option<String>,
    activity: Option<String>,
    memos: Option<String>,
    board_cmd: Option<String>,
    menu_mouse: bool,
}

/// Read every source, in the order the draw needs them, with NO proof yet.
///
/// A failure here is pre-proof: stderr alone, no draw and no client message.
fn read_sources(
    root: &Path,
    captured: &Captured,
    view: ShowView,
    err: &mut impl Write,
) -> Option<ShowSources> {
    let Some(server) = crate::doors::caller_server() else {
        let _ = writeln!(
            err,
            "ae session menu: no calling tmux server, so ae cannot prove what was clicked."
        );
        return None;
    };
    let Some(core) = crate::shape::resolved_exe() else {
        let _ = writeln!(
            err,
            "ae session menu: ae cannot name its own executable, so it cannot offer the actions."
        );
        return None;
    };
    let option = live_identity(&server, &captured.session_id);
    let dir = crate::lifecycle::sessions_dir(root).join(&captured.session);
    let meta = MetaSource::read(&dir);
    // The event container is read ONLY under a proven correlation: without it,
    // no event is attributable to this session incarnation.
    let events = if correlated(&option, &meta) {
        crate::store::open(&dir).events_source()
    } else {
        crate::store::SourceRead::Absent
    };
    let now = crate::time::Timestamp::now();
    let rows = root_rows(&option, &meta, &events, now);
    let facts = fact_rows(&option, &meta);
    let dialog = match view {
        ShowView::Root | ShowView::Board => Vec::new(),
        ShowView::Activity => activity_cells(&option, &meta, &events, now),
        ShowView::Memos => memo_cells(&option, &meta, &crate::store::open(&dir).memo_source(), now),
    };
    // The transcript read runs ONLY for its own view: no other draw pays
    // for a scan it never shows.
    let home = crate::doors::home();
    let board = match view {
        ShowView::Board => board_cells(
            &captured.session,
            &dir,
            home.as_deref(),
            &option,
            &meta,
            now,
        ),
        ShowView::Root | ShowView::Activity | ShowView::Memos => BoardRows::default(),
    };
    let config = crate::doors::config_file(crate::shape::current(), root);
    let launcher = crate::session_tmux::picker_launcher(
        crate::shape::current(),
        &core,
        root,
        &config,
        &server,
    );
    let row = |step: &[&str]| row_command(captured, &launcher, step);
    let stop = (!launcher.is_empty()).then(|| row(&[CONFIRM, "--action", STOP]));
    let end = (!launcher.is_empty()).then(|| row(&[CONFIRM, "--action", END]));
    let activity = (!launcher.is_empty()).then(|| row(&[SHOW, "--activity"]));
    let memos = (!launcher.is_empty()).then(|| row(&[SHOW, "--memos"]));
    let board_cmd = (!launcher.is_empty()).then(|| row(&[SHOW, "--board"]));
    let menu_mouse = match crate::transport::probe_tmux_version(&server) {
        crate::tmux::VersionProbe::Answered(found) => {
            crate::tmux_floor::Probe::Server(found).menu_mouse()
        }
        crate::tmux::VersionProbe::NoServer | crate::tmux::VersionProbe::Unreachable => false,
    };
    Some(ShowSources {
        server,
        facts,
        rows,
        dialog,
        board,
        stop,
        end,
        activity,
        memos,
        board_cmd,
        menu_mouse,
    })
}

/// `show` reads every source, proves the click ONCE, draws the root or one
/// dialog. Post-proof neither refuses FIT nor ENRICHMENT; only a tmux-refused
/// DRAW reports to the client and exits nonzero.
fn run_show(root: &Path, captured: &Captured, view: ShowView, err: &mut impl Write) -> u8 {
    let Some(sources) = read_sources(root, captured, view, err) else {
        return crate::entry::EXIT_FAILED;
    };
    // THE ONE PROOF, immediately before the fit and the draw; nothing reads
    // the world after it.
    let Some(clicker) = prove_clicker(captured, err) else {
        return crate::entry::EXIT_FAILED;
    };
    let (width, height) = (clicker.client.width, clicker.client.height);
    let menu = match view {
        ShowView::Root => select_root(
            &captured.session,
            &sources.facts,
            &sources.rows,
            sources.activity.as_deref(),
            sources.memos.as_deref(),
            sources.board_cmd.as_deref(),
            Destructive {
                stop: sources.stop.as_deref(),
                end: sources.end.as_deref(),
            },
            (width, height),
        ),
        ShowView::Activity => select_aligned_dialog(
            "Activity",
            &sources.dialog,
            ACTIVITY_FIXED_CAPS,
            width,
            height,
        ),
        ShowView::Memos => {
            select_aligned_dialog("Memos", &sources.dialog, MEMO_FIXED_CAPS, width, height)
        }
        ShowView::Board => {
            select_board_dialog("Board", &sources.board, BOARD_FIXED_CAPS, width, height)
        }
    };
    if !crate::transport::display_menu_centred(
        &sources.server,
        &captured.client,
        &captured.pane,
        &menu,
        sources.menu_mouse,
    ) {
        report(
            Some(&sources.server),
            captured,
            "tmux refused to draw the session menu; nothing was done.",
            err,
        );
        return crate::entry::EXIT_FAILED;
    }
    0
}

/// The invoking attachment, proven to be the one that clicked.
struct Clicker {
    server: ServerId,
    client: crate::tmux::MenuClient,
}

/// Say `text` on the captured client, and on stderr whatever tmux does.
///
/// The invoking human is looking at a menu, not at a `run-shell` job's stderr,
/// so the client is the primary channel — but the stream is still written, so
/// a lost client is not a silent failure.
fn report(server: Option<&ServerId>, captured: &Captured, text: &str, err: &mut impl Write) {
    if let Some(server) = server {
        let _ = crate::transport::display_client_message(server, &captured.client, text);
    }
    let _ = writeln!(err, "ae session menu: {text}");
}

/// Prove the SERVER the click happened on and the ATTACHMENT that made it.
///
/// In `confirm` and `apply` this comes first: until ae knows which human is
/// owed the answer it cannot report a refusal, and until it knows the server no
/// other captured fact means anything. In `show` it is deliberately the ONE
/// FINAL proof, after every source read, so the fit and the draw use the live
/// dimensions it just returned and no world read follows it.
fn prove_clicker(captured: &Captured, err: &mut impl Write) -> Option<Clicker> {
    let Some(server) = crate::doors::caller_server() else {
        let _ = writeln!(
            err,
            "ae session menu: no calling tmux server, so ae cannot prove what was clicked."
        );
        return None;
    };
    let Some(identity) = crate::transport::observe_server_identity(&server) else {
        report(
            None,
            captured,
            "the tmux server did not answer with its identity; nothing was done.",
            err,
        );
        return None;
    };
    if identity.pid != captured.server_pid || identity.start != captured.server_start {
        report(
            None,
            captured,
            "this tmux server restarted since the menu was opened; nothing was done.",
            err,
        );
        return None;
    }
    let Some(client) = crate::transport::observe_menu_client(&server, &captured.client) else {
        let _ = writeln!(
            err,
            "ae session menu: client {:?} is no longer attached; nothing was done.",
            captured.client
        );
        return None;
    };
    if client.pid != captured.client_pid {
        let _ = writeln!(
            err,
            "ae session menu: client {:?} is a different attachment now; nothing was done.",
            captured.client
        );
        return None;
    }
    Some(Clicker { server, client })
}

/// Prove the TARGET is the session that was clicked and that ae owns it, and
/// return ae's own identity for its state directory.
fn prove_target(
    root: &Path,
    captured: &Captured,
    clicker: &Clicker,
    err: &mut impl Write,
) -> Option<String> {
    let server = &clicker.server;
    if !crate::lifecycle::name_is_usable(root, &captured.session) {
        report(
            Some(server),
            captured,
            &format!("'{}' is not an ae session ae owns.", captured.session),
            err,
        );
        return None;
    }
    let Some(live) = crate::lifecycle::live_id(server, &captured.session) else {
        report(
            Some(server),
            captured,
            &format!("'{}' is not running any more.", captured.session),
            err,
        );
        return None;
    };
    if live != captured.session_id {
        report(
            Some(server),
            captured,
            &format!(
                "'{}' is a different session now ({live} was {}); nothing was done.",
                captured.session, captured.session_id
            ),
            err,
        );
        return None;
    }
    let Some(owner) = crate::transport::observe_pane_owner(server, &captured.pane) else {
        report(
            Some(server),
            captured,
            "the clicked pane is gone; nothing was done.",
            err,
        );
        return None;
    };
    if owner.session != captured.session {
        report(
            Some(server),
            captured,
            "the clicked pane moved to another session; nothing was done.",
            err,
        );
        return None;
    }
    // ae'S OWN RECORD: a state directory replaced under the same name is a
    // different session, whatever tmux still calls it.
    let dir = crate::lifecycle::sessions_dir(root).join(&captured.session);
    let Ok(bytes) = crate::meta::read_bytes(&dir) else {
        report(
            Some(server),
            captured,
            &format!("ae cannot read the metadata of '{}'.", captured.session),
            err,
        );
        return None;
    };
    if captured.action == PAUSE_ORCHESTRATOR
        && crate::meta::meta_agent_role(&bytes) != crate::meta::MetaAgentRole::Role
    {
        report(
            Some(server),
            captured,
            &format!(
                "'{}' no longer proves the orchestrator role; nothing was done.",
                captured.session
            ),
            err,
        );
        return None;
    }
    let uuid = crate::archive::canonical_uuid(&crate::lifecycle::meta_value(&bytes, "session_id"));
    if uuid.is_empty() {
        report(
            Some(server),
            captured,
            &format!("'{}' records no session identity.", captured.session),
            err,
        );
        return None;
    }
    if !captured.uuid.is_empty() && captured.uuid != uuid {
        report(
            Some(server),
            captured,
            &format!(
                "the state of '{}' was replaced since the menu was opened; nothing was done.",
                captured.session
            ),
            err,
        );
        return None;
    }
    Some(uuid)
}

/// Say `text` on the clicking client and give no answer: the shape of every
/// refusal that leaves nothing done.
fn refused<T>(
    clicker: &Clicker,
    captured: &Captured,
    text: &str,
    err: &mut impl Write,
) -> Option<T> {
    report(Some(&clicker.server), captured, text, err);
    None
}

/// What ending the clicked session would do, read from the world now: the
/// session's recorded server must be the server that was clicked, and the
/// End owner's own expectation is built against it with `deadline`. `None`
/// after saying why on the client.
fn prove_end(
    root: &Path,
    captured: &Captured,
    clicker: &Clicker,
    uuid: &str,
    deadline: i64,
    err: &mut impl Write,
) -> Option<crate::lifecycle::end::EndExpectation> {
    let session = &captured.session;
    let Some(recorded) = crate::lifecycle::recorded_server(root, session) else {
        return refused(
            clicker,
            captured,
            &format!("'{session}' records no tmux server ae can prove; nothing was done."),
            err,
        );
    };
    if recorded != clicker.server
        && !crate::fleet_read::SocketPaths::live().proven_same(&clicker.server, &recorded)
    {
        return refused(
            clicker,
            captured,
            &format!("'{session}' is recorded on a different tmux server; nothing was done."),
            err,
        );
    }
    let expect = match crate::lifecycle::end::EndExpectation::unattended(
        root, session, uuid, recorded, false, deadline,
    ) {
        Ok(expect) => expect,
        Err(why) => {
            return refused(
                clicker,
                captured,
                &format!("'{session}' cannot be ended: {why}; nothing was done."),
                err,
            );
        }
    };
    // The clicker proof matched the captured server process; the expectation
    // read its own, so a restart between the two proofs must not rebind this
    // End to the server that replaced the one the menu was opened on.
    if !expect.is_on_server(&captured.server_pid, &captured.server_start) {
        return refused(
            clicker,
            captured,
            &format!("'{session}' is on a tmux server that restarted; nothing was done."),
            err,
        );
    }
    if expect.live_id() != Some(captured.session_id.as_str()) {
        return refused(
            clicker,
            captured,
            &format!("'{session}' is a different session now; nothing was done."),
            err,
        );
    }
    Some(expect)
}

/// `_session-menu confirm …` — prove the click, then ask the human.
fn run_confirm(root: &Path, captured: &Captured, err: &mut impl Write) -> u8 {
    let Some(clicker) = prove_clicker(captured, err) else {
        return crate::entry::EXIT_FAILED;
    };
    let Some(uuid) = prove_target(root, captured, &clicker, err) else {
        return crate::entry::EXIT_FAILED;
    };
    let Some(core) = crate::shape::resolved_exe() else {
        report(
            Some(&clicker.server),
            captured,
            "ae cannot name its own executable, so it cannot offer the action.",
            err,
        );
        return crate::entry::EXIT_FAILED;
    };
    let deadline = crate::time::Timestamp::now().epoch() + CONFIRM_WINDOW_SECS;
    let ending = captured.action == END;
    let menu = if ending {
        let Some(expect) = prove_end(root, captured, &clicker, &uuid, deadline, err) else {
            return END_REFUSED;
        };
        let sealed = Captured {
            consequence: expect.consequence().to_owned(),
            ..captured.clone()
        };
        let apply = crate::tmux::menu_run_shell_command(&sealed.apply_argv(&core, &uuid, deadline));
        end_confirmation(&captured.session, &expect.lines(), &apply)
    } else {
        let apply =
            crate::tmux::menu_run_shell_command(&captured.apply_argv(&core, &uuid, deadline));
        if captured.action == PAUSE_ORCHESTRATOR {
            pause_confirmation(&captured.session, &apply)
        } else {
            stop_confirmation(&captured.session, &apply)
        }
    };
    // THE WHOLE QUESTION OR NONE OF IT. tmux would trim the consequence and
    // still draw a destructive row; a question a human cannot read in full is
    // not a question ae is willing to ask.
    let (columns, rows) = menu_budget(&menu);
    if clicker.client.width < columns || clicker.client.height < rows {
        let verb = if ending { "ending" } else { "stopping" };
        report(
            Some(&clicker.server),
            captured,
            &format!(
                "this terminal is {}x{}; saying what {verb} '{}' does needs {columns}x{rows}.",
                clicker.client.width, clicker.client.height, captured.session
            ),
            err,
        );
        return crate::entry::EXIT_FAILED;
    }
    // The same capability split the status bindings were installed under: a
    // 3.4 menu is keyboard-driven, and passing `-M` to it fails the draw. The
    // End question is keyboard-driven on every version: with `-M` tmux focuses
    // no row, so Enter would answer nothing and Cancel would not be the
    // default it is drawn as.
    let menu_mouse = !ending
        && match crate::transport::probe_tmux_version(&clicker.server) {
            crate::tmux::VersionProbe::Answered(found) => {
                crate::tmux_floor::Probe::Server(found).menu_mouse()
            }
            crate::tmux::VersionProbe::NoServer | crate::tmux::VersionProbe::Unreachable => false,
        };
    if !crate::transport::display_menu_centred(
        &clicker.server,
        &captured.client,
        &captured.pane,
        &menu,
        menu_mouse,
    ) {
        report(
            Some(&clicker.server),
            captured,
            "tmux refused to draw the confirmation; nothing was done.",
            err,
        );
        return crate::entry::EXIT_FAILED;
    }
    0
}

/// `_session-menu apply …` — the human answered; prove it all again, then hand
/// the operation to the lifecycle owner.
fn run_apply(
    root: &Path,
    captured: &Captured,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    // THE CLICKER FIRST, even for a refusal: an expired answer that reports
    // only to a `run-shell` job's stderr is an answer nobody ever sees. Proving
    // the attachment writes nothing, so the deadline still gates every effect.
    let Some(clicker) = prove_clicker(captured, err) else {
        return Ok(crate::entry::EXIT_FAILED);
    };
    let now = crate::time::Timestamp::now().epoch();
    if now > captured.deadline {
        report(
            Some(&clicker.server),
            captured,
            &format!(
                "this confirmation for '{}' expired; nothing was done — ask again.",
                captured.session
            ),
            err,
        );
        return Ok(crate::entry::EXIT_FAILED);
    }
    if now < captured.deadline - CONFIRM_WINDOW_SECS {
        report(
            Some(&clicker.server),
            captured,
            &format!(
                "this confirmation for '{}' is stamped in the future; nothing was done.",
                captured.session
            ),
            err,
        );
        return Ok(crate::entry::EXIT_FAILED);
    }
    let Some(uuid) = prove_target(root, captured, &clicker, err) else {
        return Ok(crate::entry::EXIT_FAILED);
    };
    if captured.action == END {
        return apply_end(root, captured, &clicker, &uuid, out, err);
    }
    let code = crate::lifecycle::stop_confirmed(
        root,
        &crate::lifecycle::StopExpectation {
            session_id: captured.session_id.clone(),
            uuid,
            server_pid: captured.server_pid.clone(),
            server_start: captured.server_start.clone(),
            deadline: captured.deadline,
            client: captured.client.clone(),
            client_pid: captured.client_pid.clone(),
            server: clicker.server.clone(),
            require_meta_agent: captured.action == PAUSE_ORCHESTRATOR,
        },
        &captured.session,
        out,
        err,
    )?;
    if code != 0 {
        // This process is a tmux job: its streams reach nobody. The human who
        // answered the question is owed the answer.
        report(
            Some(&clicker.server),
            captured,
            &format!("could not start the stop of '{}'.", captured.session),
            err,
        );
    }
    Ok(code)
}

/// The End the human confirmed, handed to the existing End owner. What the
/// confirmation showed was one consequence word; the expectation is built from
/// the world again with the deadline `confirm` stamped, and it must still say
/// that word. The detached owner then proves the rest again under the
/// session's lifecycle lock before anything is written.
fn apply_end(
    root: &Path,
    captured: &Captured,
    clicker: &Clicker,
    uuid: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Some(expect) = prove_end(root, captured, clicker, uuid, captured.deadline, err) else {
        return Ok(END_REFUSED);
    };
    if expect.consequence() != captured.consequence {
        report(
            Some(&clicker.server),
            captured,
            &format!(
                "what ending '{}' does changed since the menu was opened; nothing was done.",
                captured.session
            ),
            err,
        );
        return Ok(END_REFUSED);
    }
    let code = crate::lifecycle::end::end_confirmed_via(
        root,
        &expect,
        &captured.session,
        crate::transport::run_detached,
        out,
        err,
    )?;
    if code != 0 {
        report(
            Some(&clicker.server),
            captured,
            &format!("could not start the end of '{}'.", captured.session),
            err,
        );
    }
    Ok(code)
}

/// `_session-menu <step> …` — the whole internal chain.
///
/// # Errors
/// Propagates a write failure on the caller's streams.
pub fn run(
    root: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (step, captured) = match parse(tail) {
        Ok(parsed) => parsed,
        Err(refusal) => {
            writeln!(err, "ae session menu: {}", refusal.message())?;
            return Ok(refusal.code());
        }
    };
    match step {
        Step::Show(view) => Ok(run_show(root, &captured, view, err)),
        Step::Confirm => Ok(run_confirm(root, &captured, err)),
        Step::Apply => run_apply(root, &captured, out, err),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PAUSE_ORCHESTRATOR, Refusal, RootRow, STOP, STOP_ROW_LABEL, Step, menu_budget, parse,
        pause_confirmation, stop_confirmation,
    };

    /// The destructive group of a client that offers Stop and nothing else.
    fn stop_only(command: &str) -> super::Destructive<'_> {
        super::Destructive {
            stop: Some(command),
            end: None,
        }
    }

    fn argv(step: &str, extra: &[&str]) -> Vec<String> {
        let mut words = vec![
            step,
            "--action",
            "stop",
            "--client",
            "/dev/ttys004",
            "--client-pid",
            "4242",
            "--session",
            "aedev",
            "--session-id",
            "$7",
            "--pane",
            "%12",
            "--server-pid",
            "911",
            "--server-start",
            "1789109660",
        ];
        words.extend_from_slice(extra);
        words.into_iter().map(ToOwned::to_owned).collect()
    }

    /// The show argv: the same seven captured facts, and no action.
    fn show_argv(extra: &[&str]) -> Vec<String> {
        let mut words: Vec<String> = [
            "show",
            "--client",
            "/dev/ttys004",
            "--client-pid",
            "4242",
            "--session",
            "aedev",
            "--session-id",
            "$7",
            "--pane",
            "%12",
            "--server-pid",
            "911",
            "--server-start",
            "1789109660",
        ]
        .into_iter()
        .map(ToOwned::to_owned)
        .collect();
        words.extend(extra.iter().map(|word| (*word).to_owned()));
        words
    }

    #[test]
    fn a_confirm_argv_is_every_captured_fact_and_nothing_minted_yet() {
        let (step, captured) = parse(&argv("confirm", &[])).expect("the confirm grammar");
        assert_eq!(step, Step::Confirm);
        assert_eq!(captured.action, STOP);
        assert_eq!(captured.client, "/dev/ttys004");
        assert_eq!(captured.session_id, "$7");
        assert_eq!(captured.pane, "%12");
        assert_eq!(captured.server_start, "1789109660");
        assert!(
            captured.uuid.is_empty() && captured.deadline == 0,
            "confirm mints the identity snapshot and the deadline; it is not given them"
        );
    }

    #[test]
    fn confirm_refuses_to_be_handed_the_facts_it_is_supposed_to_mint() {
        let refusal = parse(&argv(
            "confirm",
            &["--uuid", "1b4e28ba-2fa1-11d2-883f-0016d3cc4321"],
        ))
        .expect_err("a minted field on confirm");
        assert!(matches!(refusal, Refusal::Usage(_)), "{refusal:?}");
    }

    #[test]
    fn an_apply_argv_carries_the_snapshot_and_the_deadline() {
        let (step, captured) = parse(&argv(
            "apply",
            &[
                "--uuid",
                "1B4E28BA-2FA1-11D2-883F-0016D3CC4321",
                "--deadline",
                "1789109780",
            ],
        ))
        .expect("the apply grammar");
        assert_eq!(step, Step::Apply);
        assert_eq!(captured.uuid, "1b4e28ba-2fa1-11d2-883f-0016d3cc4321");
        assert_eq!(captured.deadline, 1_789_109_780);
    }

    #[test]
    fn every_identity_field_is_an_allowlist() {
        for (flag, bad) in [
            ("--client", "/dev/tty;rm -rf /"),
            ("--client", "$(id)"),
            ("--session", "not a name"),
            ("--session", "ae#{session_name}"),
            ("--session-id", "7"),
            ("--session-id", "$"),
            ("--pane", "$12"),
            ("--server-pid", "-1"),
            ("--server-pid", "0"),
            ("--server-start", "x"),
            ("--client-pid", ""),
        ] {
            let mut words = argv("confirm", &[]);
            let at = words
                .iter()
                .position(|word| word == flag)
                .expect("the flag is in the fixture");
            words[at + 1] = bad.to_owned();
            let refusal = parse(&words).expect_err("{flag} {bad} must be refused");
            assert!(
                matches!(refusal, Refusal::Field(_)),
                "{flag} {bad:?}: {refusal:?}"
            );
        }
    }

    #[test]
    fn an_action_the_menu_does_not_offer_is_refused_rather_than_guessed() {
        for unoffered in ["purge", "kill", "End"] {
            let mut words = argv("confirm", &[]);
            let at = words
                .iter()
                .position(|word| word == "--action")
                .expect("the flag is in the fixture");
            words[at + 1] = unoffered.to_owned();
            assert!(
                matches!(
                    parse(&words).expect_err("an action the menu does not offer"),
                    Refusal::Field(_)
                ),
                "{unoffered}"
            );
        }
    }

    #[test]
    fn a_repeated_flag_is_an_ambiguity_not_a_last_one_wins() {
        let refusal = parse(&argv("confirm", &["--session", "other"]))
            .expect_err("two sessions is not a choice");
        assert!(matches!(refusal, Refusal::Usage(_)), "{refusal:?}");
    }

    /// tmux trims a row it cannot fit and draws the menu anyway, so a
    /// confirmation that fits by luck is a consequence the human never read.
    /// The budget is measured from the ROWS, never assumed from a constant.
    #[test]
    fn the_confirmation_budget_is_measured_from_its_own_rows() {
        let menu = stop_confirmation("aedev", "run-shell -b 'apply'");
        let (columns, rows) = menu_budget(&menu);
        let widest = menu
            .items
            .iter()
            .map(|item| item.label.chars().count())
            .max()
            .expect("the confirmation has rows");
        assert!(
            columns > widest,
            "{columns} columns cannot hold a {widest}-character row"
        );
        assert!(
            columns > 46,
            "46 was the guessed constant and it is too narrow for these rows: {columns}"
        );
        assert!(rows > menu.items.len(), "borders and the status line");

        // The exact target is part of the consequence, so a longer name needs
        // a wider client — a fixed budget could not know that.
        let long = "a".repeat(120);
        let (wide, _) = menu_budget(&stop_confirmation(&long, "run-shell -b 'apply'"));
        assert!(
            wide > columns + 100,
            "a {}-character session name must widen the budget: {wide} vs {columns}",
            long.len()
        );

        // The destructive row carries a key, and tmux spends columns on it.
        let keyed = menu
            .items
            .iter()
            .find(|item| !item.key.is_empty() && item.label.starts_with("Stop '"))
            .expect("the destructive row");
        assert!(
            columns >= keyed.label.chars().count() + keyed.key.chars().count() + 7,
            "the key column is part of the budget: {columns}"
        );
    }

    #[test]
    fn the_confirmation_puts_cancel_first_and_the_destructive_row_last() {
        let menu = stop_confirmation("aedev", "run-shell -b 'apply'");
        assert!(menu.title.contains("aedev"));
        let first = menu.items.first().expect("a first row");
        assert_eq!(first.label, "Cancel");
        assert!(
            matches!(&first.action, crate::tmux::MenuAction::Run(command) if command.is_empty()),
            "cancel queues nothing"
        );
        let last = menu.items.last().expect("a last row");
        assert_eq!(last.label, "Stop 'aedev' now");
        assert_eq!(last.key, "S");
        assert!(
            matches!(&last.action, crate::tmux::MenuAction::Run(command) if command == "run-shell -b 'apply'")
        );
        assert!(
            menu.items
                .iter()
                .any(|item| item.label.contains("PRESERVED")),
            "the consequence is on the menu, not only in the docs"
        );
        assert!(
            menu.items
                .iter()
                .filter(|item| matches!(item.action, crate::tmux::MenuAction::Run(_)))
                .count()
                == 2,
            "exactly two rows are choosable: cancel and the destructive one"
        );
    }

    #[test]
    fn the_end_confirmation_puts_cancel_first_and_end_last_under_a_key_of_its_own() {
        let said = vec![
            "It is removed from the session list.".to_owned(),
            "Its history is kept in the archive.".to_owned(),
        ];
        let menu = super::end_confirmation("aedev", &said, "run-shell -b 'apply'");
        assert_eq!(menu.title, "End session 'aedev'?");
        let first = menu.items.first().expect("a first row");
        assert_eq!(first.label, "Cancel");
        assert!(
            matches!(&first.action, crate::tmux::MenuAction::Run(command) if command.is_empty()),
            "cancel queues nothing"
        );
        let last = menu.items.last().expect("a last row");
        assert_eq!(last.label, "End 'aedev' now");
        assert_eq!(last.key, "E");
        assert!(
            matches!(&last.action, crate::tmux::MenuAction::Run(command) if command == "run-shell -b 'apply'")
        );
        for line in &said {
            assert!(
                menu.items.iter().any(|item| &item.label == line
                    && matches!(item.action, crate::tmux::MenuAction::Disabled)),
                "the consequence is on the menu as unchoosable text: {line}"
            );
        }
        assert_eq!(
            menu.items
                .iter()
                .filter(|item| matches!(item.action, crate::tmux::MenuAction::Run(_)))
                .count(),
            2,
            "exactly two rows are choosable: cancel and the destructive one"
        );
        let stop = stop_confirmation("aedev", "run-shell -b 'apply'");
        assert_ne!(
            stop.items.last().map(|item| item.key.as_str()),
            Some(last.key.as_str()),
            "End and Stop never answer to one key"
        );
    }

    #[test]
    fn the_root_sets_stop_and_end_together_below_one_rule_after_every_safe_row() {
        let rows = vec![RootRow::Declaration("s (3m)".to_owned())];
        let (activity, memos, stop_cmd, end_cmd) = (
            "run-shell -b 'a'",
            "run-shell -b 'm'",
            "run-shell -b 's'",
            "run-shell -b 'e'",
        );
        let menu = super::root_menu_full(
            "aedev",
            &["f".to_owned()],
            &rows,
            Some(activity),
            Some(memos),
            None,
            super::Destructive {
                stop: Some(stop_cmd),
                end: Some(end_cmd),
            },
        );
        let at = |label: &str| menu.items.iter().position(|item| item.label == label);
        let (flip, stop, end) = (
            at(super::FLIP_ROW_LABEL).expect("Flip"),
            at(STOP_ROW_LABEL).expect("Stop"),
            at(super::END_ROW_LABEL).expect("End"),
        );
        assert_eq!(end, stop + 1, "End sits beside Stop");
        assert_eq!(end, menu.items.len() - 1, "the group is last");
        let rule = &menu.items[stop - 1];
        assert!(
            rule.label.is_empty() && matches!(rule.action, crate::tmux::MenuAction::Disabled),
            "a rule separates the group: {rule:?}"
        );
        assert!(flip < stop - 1, "every safe row comes before the rule");
        let end_row = &menu.items[end];
        assert_eq!(end_row.key, "e");
        assert!(matches!(&end_row.action, crate::tmux::MenuAction::Run(c) if c == end_cmd));
        let stop_row = &menu.items[stop];
        assert_eq!(stop_row.key, "s");

        // Without a launcher there is no group at all, and no stray rule.
        let none = super::root_menu_full(
            "aedev",
            &[],
            &rows,
            None,
            None,
            None,
            super::Destructive::default(),
        );
        let last = none.items.last().expect("a row");
        assert_eq!(last.label, super::FLIP_ROW_LABEL, "{:?}", none.items);
    }

    fn both<'a>() -> super::Destructive<'a> {
        super::Destructive {
            stop: Some("run-shell -b 's'"),
            end: Some("run-shell -b 'e'"),
        }
    }

    #[test]
    fn every_rung_down_to_the_action_floor_keeps_stop_and_end_together_below_a_rule() {
        let row = RootRow::Declaration("s (3m)".to_owned());
        for (tag, menu) in [
            ("floor", super::floor_menu("aedev", both())),
            (
                "status-only",
                super::status_only_menu("aedev", &row, both()),
            ),
        ] {
            let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
            let count = labels.len();
            assert_eq!(
                &labels[count - 2..],
                [STOP_ROW_LABEL, super::END_ROW_LABEL],
                "{tag}"
            );
            let rule = &menu.items[count - 3];
            assert!(
                rule.label.is_empty() && matches!(rule.action, crate::tmux::MenuAction::Disabled),
                "{tag}: a rule sets the group apart: {labels:?}"
            );
            assert!(labels.contains(&super::FLIP_ROW_LABEL), "{tag}: {labels:?}");
        }
    }

    #[test]
    fn the_ladder_drops_end_only_for_a_client_too_small_for_the_action_floor() {
        let rows: Vec<RootRow> = ["s (3m)", "t (4s)", "u (5s)"]
            .into_iter()
            .map(|text| RootRow::Declaration(text.to_owned()))
            .collect();
        let pick = |height: usize| {
            super::select_root("aedev", &[], &rows, None, None, None, both(), (200, height))
        };
        let labels = |menu: &crate::tmux::Menu| -> Vec<String> {
            menu.items.iter().map(|item| item.label.clone()).collect()
        };
        let (_, status_rows) = menu_budget(&super::status_only_menu("aedev", &rows[0], both()));
        let (_, floor_rows) = menu_budget(&super::floor_menu("aedev", both()));
        let (_, minimum_rows) = menu_budget(&super::minimum_floor_menu("aedev", both().stop));
        assert!(
            minimum_rows < floor_rows && floor_rows < status_rows,
            "the three rungs are told apart by height: {minimum_rows} {floor_rows} {status_rows}"
        );
        let status = labels(&pick(status_rows));
        assert!(
            status.iter().any(|label| label.contains("s (3m)")),
            "{status:?}"
        );
        assert!(
            status.iter().all(|label| !label.contains("t (4s)")),
            "{status:?}"
        );
        assert!(
            status.iter().any(|label| label == super::END_ROW_LABEL),
            "{status:?}"
        );
        let floor = labels(&pick(floor_rows));
        assert_eq!(
            floor,
            [
                super::FLIP_ROW_LABEL,
                "",
                STOP_ROW_LABEL,
                super::END_ROW_LABEL
            ]
            .map(str::to_owned),
            "the action floor"
        );
        let minimum = labels(&pick(floor_rows - 1));
        assert_eq!(
            minimum,
            [super::FLIP_ROW_LABEL, STOP_ROW_LABEL].map(str::to_owned),
            "the one case that drops End and its rule keeps Flip and Stop"
        );
        let tiny = labels(&pick(2));
        assert_eq!(tiny, minimum, "below every rung, today's trim behaviour");
    }

    #[test]
    fn an_end_apply_carries_one_closed_consequence_word_and_nothing_else_may() {
        let end_argv = |step: &str, extra: &[&str]| {
            let mut words = argv(step, extra);
            let at = words
                .iter()
                .position(|word| word == "--action")
                .expect("the flag is in the fixture");
            words[at + 1] = "end".to_owned();
            words
        };
        let apply = [
            "--uuid",
            "1b4e28ba-2fa1-11d2-883f-0016d3cc4321",
            "--deadline",
            "1789109780",
        ];
        for word in ["keep", "keep+push", "nothing", "nothing+push"] {
            let mut extra = apply.to_vec();
            extra.extend(["--consequence", word]);
            let (step, captured) = parse(&end_argv("apply", &extra)).expect(word);
            assert_eq!(step, Step::Apply);
            assert_eq!(captured.action, super::END);
            assert_eq!(captured.consequence, word);
            let again = captured.apply_argv(
                std::path::Path::new("/core/ae"),
                "1b4e28ba-2fa1-11d2-883f-0016d3cc4321",
                1_789_109_780,
            );
            assert!(
                again
                    .windows(2)
                    .any(|pair| pair[0] == "--consequence" && pair[1] == word),
                "{word}: {again:?}"
            );
        }
        for bad in ["purge", "", "KEEP", "keep+", "keep+purge", "delete"] {
            let mut extra = apply.to_vec();
            extra.extend(["--consequence", bad]);
            assert!(
                matches!(
                    parse(&end_argv("apply", &extra)),
                    Err(Refusal::Field(_) | Refusal::Usage(_))
                ),
                "{bad:?} is no consequence word"
            );
        }
        assert!(
            matches!(
                parse(&end_argv("apply", &apply)),
                Err(Refusal::Field(_) | Refusal::Usage(_))
            ),
            "an end apply without its consequence is refused"
        );
        let mut stop_extra = apply.to_vec();
        stop_extra.extend(["--consequence", "keep"]);
        assert!(
            parse(&argv("apply", &stop_extra)).is_err(),
            "only an end apply carries a consequence"
        );
        assert!(
            parse(&end_argv("confirm", &["--consequence", "keep"])).is_err(),
            "confirm mints the consequence; it does not take it"
        );
        assert!(
            parse(&end_argv("confirm", &[])).is_ok(),
            "confirm --action end is offered"
        );
    }

    #[test]
    fn pause_is_state_preserving_and_names_only_the_exact_resume_route() {
        for (session, route) in [
            ("orchestrator", "ae orchestrator --no-attach"),
            ("renamed", "ae renamed --no-attach"),
        ] {
            let menu = pause_confirmation(session, "run-shell -b 'apply'");
            assert!(
                menu.title.starts_with("Pause orchestrator"),
                "{}",
                menu.title
            );
            let first = menu.items.first().expect("a first row");
            assert_eq!(first.label, "Cancel");
            assert!(
                matches!(&first.action, crate::tmux::MenuAction::Run(command) if command.is_empty())
            );
            assert!(
                menu.items.iter().any(|item| item
                    .label
                    .contains("state, worktree and conversations are PRESERVED")),
                "pause consequence missing for {session}"
            );
            assert!(
                menu.items.iter().any(|item| item.label.contains(route)),
                "resume route missing for {session}"
            );
            let last = menu.items.last().expect("a last row");
            assert_eq!(last.label, format!("Pause '{session}' now"));
            assert_eq!(last.key, "P");
            assert!(
                matches!(&last.action, crate::tmux::MenuAction::Run(command) if command == "run-shell -b 'apply'")
            );
            assert_eq!(
                menu.items
                    .iter()
                    .filter(|item| matches!(item.action, crate::tmux::MenuAction::Run(_)))
                    .count(),
                2,
                "Cancel and Pause are the only choices"
            );
        }
    }

    /// The Flip row's action is the binding's exact constant, moved intact into
    /// the delegated draw.
    #[test]
    fn the_flip_row_is_the_exact_action_word() {
        let menu = super::minimum_floor_menu("aedev", Some("run-shell -b 'stop'"));
        let flip = menu.items.first().expect("the Flip row");
        assert_eq!(flip.label, super::FLIP_ROW_LABEL);
        assert_eq!(flip.key, super::FLIP_ROW_KEY);
        assert!(
            matches!(
                &flip.action,
                crate::tmux::MenuAction::Run(command)
                    if command == crate::tmux::MOUSE_DOWN_STATUS_MENU_ACTION
            ),
            "the Flip action word must be byte-identical to the binding's"
        );
    }

    /// The Stop row re-execs the SAME confirm step with the same seven facts
    /// today's binding splices, and never carries an identity of its own.
    #[test]
    fn the_stop_row_carries_every_action_fact_and_matches_todays_argv() {
        let captured = super::parse(&show_argv(&[])).expect("the show grammar").1;
        let launcher = vec!["/opt/ae".to_owned()];
        let stop = super::row_command(&captured, &launcher, &[super::CONFIRM, "--action", STOP]);
        let menu = super::minimum_floor_menu("aedev", Some(&stop));
        let row = menu.items.last().expect("the Stop row");
        assert_eq!(row.label, STOP_ROW_LABEL);
        assert_eq!(row.key, "s");
        let crate::tmux::MenuAction::Run(command) = &row.action else {
            panic!("the Stop row runs something");
        };
        // BYTE-EXACT against an independently built argv: a flag/value check
        // alone stays green when two values are swapped, and a swapped pair
        // makes every Stop refuse at the proof.
        let expected = crate::tmux::menu_run_shell_command(
            &[
                "/opt/ae",
                crate::cli::SESSION_MENU,
                "confirm",
                "--action",
                "stop",
                "--client",
                "/dev/ttys004",
                "--client-pid",
                "4242",
                "--session",
                "aedev",
                "--session-id",
                "$7",
                "--pane",
                "%12",
                "--server-pid",
                "911",
                "--server-start",
                "1789109660",
            ]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>(),
        );
        assert_eq!(
            command, &expected,
            "the Stop action must be byte-exact to today's seven-fact confirm argv"
        );
        assert!(
            !command.contains("--uuid") && !command.contains("--deadline"),
            "the root's Stop row mints neither identity nor deadline: {command}"
        );
    }

    /// The ladder is chosen AFTER the final proof: a fit computed at build
    /// dimensions must not survive a smaller live client.
    #[test]
    fn root_reselects_its_ladder_against_live_dimensions_and_never_refuses() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let container = concat!(
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"builder","action":"state","ref":"working","summary":"one"}"#,
            "\n",
            r#"{"ts":"2026-09-13T08:00:01Z","actor":"lead","action":"state","ref":"blocked","summary":"two"}"#,
            "\n",
            r#"{"ts":"2026-09-13T08:00:02Z","actor":"colead","action":"state","ref":"waiting-user","summary":"three"}"#,
            "\n",
        );
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta(UUID_A, &["builder", "lead", "colead"]),
            &events(container),
            now,
        );
        let stop = "run-shell -b 'stop'";
        let full = super::root_menu("aedev", &rows, stop_only(stop));
        let (full_columns, full_rows) = menu_budget(&full);
        assert!(
            full_rows >= 5,
            "the full menu is taller than the floor: {full_rows}"
        );
        let floor = super::floor_menu("aedev", stop_only(stop));
        let (_, floor_rows) = menu_budget(&floor);
        assert!(floor_rows < full_rows);

        // Built for a 200x50 client, drawn for a live 80x8 one: the LIVE
        // dimensions decide, and the full three-declaration menu no longer
        // fits while the action floor must survive.
        let live = super::select_root(
            "aedev",
            &[],
            &rows,
            None,
            None,
            None,
            stop_only(stop),
            (80, 8),
        );
        let (live_columns, live_rows) = menu_budget(&live);
        assert!(
            live_columns <= 80 && live_rows <= 8,
            "the live-degraded variant must fit 80x8: {live_columns}x{live_rows}"
        );
        assert!(
            live_rows < full_rows,
            "a build-dimension fit would have picked the full menu: {live_rows}"
        );
        let labels: Vec<&str> = live.items.iter().map(|item| item.label.as_str()).collect();
        assert!(labels.contains(&super::FLIP_ROW_LABEL), "{labels:?}");
        assert!(labels.contains(&STOP_ROW_LABEL), "{labels:?}");
        assert_eq!(
            labels
                .iter()
                .filter(|label| label.contains(" state: "))
                .count(),
            1,
            "status-only keeps exactly one state row: {labels:?}"
        );

        // Below every variant, today's trim behaviour: a menu is still drawn.
        let tiny = super::select_root(
            "aedev",
            &[],
            &rows,
            None,
            None,
            None,
            stop_only(stop),
            (4, 2),
        );
        let labels: Vec<&str> = tiny.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, vec![super::FLIP_ROW_LABEL, STOP_ROW_LABEL]);
        assert!(
            full_columns > 4,
            "the fixture really is wider than the tiny client"
        );
    }

    /// Full → no-facts → no-rows → status-only → floor, in that order.
    #[test]
    fn the_ladder_drops_facts_first_then_the_dialog_rows() {
        fn has(menu: &crate::tmux::Menu, label: &str) -> bool {
            menu.items.iter().any(|item| item.label == label)
        }
        let facts = vec!["mode: local".to_owned()];
        let rows = vec![
            RootRow::Declaration("s (3m)".to_owned()),
            RootRow::Declaration("t (4s)".to_owned()),
        ];
        let (s, a, m) = ("run-shell -b 's'", "run-shell -b 'a'", "run-shell -b 'm'");
        let sel = |w, h| {
            super::select_root(
                "aedev",
                &facts,
                &rows,
                Some(a),
                Some(m),
                None,
                stop_only(s),
                (w, h),
            )
        };
        let full =
            super::root_menu_full("aedev", &facts, &rows, Some(a), Some(m), None, stop_only(s));
        let bare = super::root_menu("aedev", &rows, stop_only(s));
        let second =
            super::root_menu_full("aedev", &[], &rows, Some(a), Some(m), None, stop_only(s));
        let status_only = super::status_only_menu("aedev", &rows[0], stop_only(s));
        let (_, full_rows) = menu_budget(&full);
        let (_, second_rows) = menu_budget(&second);
        let (_, bare_rows) = menu_budget(&bare);
        let (_, status_rows) = menu_budget(&status_only);
        let menu = sel(200, full_rows);
        assert!(has(&menu, "mode: local") && has(&menu, "Activity…") && has(&menu, "t (4s)"));
        let menu = sel(200, second_rows);
        assert!(!has(&menu, "mode: local") && has(&menu, "Memos…") && has(&menu, "t (4s)"));
        let menu = sel(200, bare_rows);
        assert!(!has(&menu, "Activity…") && has(&menu, "t (4s)"));
        assert_eq!(menu.items.len(), bare.items.len(), "today's full root");
        let menu = sel(200, status_rows);
        assert_eq!(
            menu.items.len(),
            status_only.items.len(),
            "today's status-only bytes"
        );
        assert!(has(&menu, "s (3m)") && !has(&menu, "t (4s)"));
    }

    #[test]
    fn the_base_menu_budget_equals_todays_and_never_gains_a_refusal() {
        let stop = "run-shell -b 'apply'";
        let todays = crate::tmux::Menu {
            title: "aedev".to_owned(),
            title_style: String::new(),
            items: vec![
                crate::tmux::MenuItem {
                    label: super::FLIP_ROW_LABEL.to_owned(),
                    key: super::FLIP_ROW_KEY.to_owned(),
                    action: crate::tmux::MenuAction::Run(
                        crate::tmux::MOUSE_DOWN_STATUS_MENU_ACTION.to_owned(),
                    ),
                },
                crate::tmux::MenuItem {
                    label: STOP_ROW_LABEL.to_owned(),
                    key: "s".to_owned(),
                    action: crate::tmux::MenuAction::Run(stop.to_owned()),
                },
            ],
        };
        let floor = super::minimum_floor_menu("aedev", Some(stop));
        assert_eq!(
            menu_budget(&floor),
            menu_budget(&todays),
            "the floor IS today's base menu, measured by the one budget"
        );
        let (columns, rows) = menu_budget(&floor);
        // At exact budget and one row below it, the draw is still offered: the
        // root never refuses post-proof, and tmux trims as it always has.
        for (width, height) in [
            (columns, rows),
            (columns, rows - 1),
            (columns - 1, rows - 1),
        ] {
            let menu = super::select_root(
                "aedev",
                &[],
                &[],
                None,
                None,
                None,
                stop_only(stop),
                (width, height),
            );
            assert_eq!(menu.items.len(), floor.items.len(), "{width}x{height}");
        }
    }

    /// The full root OFFERS both dialog rows, keyed; the tail keeps today's.
    #[test]
    fn the_slice_2b_root_offers_activity_and_memos() {
        let rows = vec![RootRow::Declaration("s (3m)".to_owned())];
        let (a, m, s) = ("run-shell -b 'a'", "run-shell -b 'm'", "run-shell -b 's'");
        let menu = super::root_menu_full(
            "aedev",
            &["f".to_owned()],
            &rows,
            Some(a),
            Some(m),
            None,
            stop_only(s),
        );
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "f",
                "",
                "s (3m)",
                "",
                "Activity…",
                "Memos…",
                "",
                super::FLIP_ROW_LABEL,
                "",
                STOP_ROW_LABEL
            ]
        );
        let row = |label: &str| {
            menu.items
                .iter()
                .find(|item| item.label == label)
                .expect(label)
        };
        assert_eq!(
            [row("Activity…").key.as_str(), row("Memos…").key.as_str()],
            ["a", "m"]
        );
        assert!(matches!(&row("Activity…").action, crate::tmux::MenuAction::Run(c) if c == a));
        assert!(matches!(&row("Memos…").action, crate::tmux::MenuAction::Run(c) if c == m));
        for menu in [
            super::status_only_menu("aedev", &rows[0], stop_only(s)),
            super::floor_menu("aedev", stop_only(s)),
        ] {
            assert!(
                menu.items
                    .iter()
                    .all(|item| !item.label.contains("Activity") && !item.label.contains("Memos"))
            );
        }
    }

    #[test]
    fn show_reads_the_seven_facts_only_and_mints_nothing() {
        let (step, captured) = parse(&show_argv(&[])).expect("the show grammar");
        assert_eq!(step, Step::Show(super::ShowView::Root));
        assert_eq!(captured.session, "aedev");
        assert!(captured.action.is_empty() && captured.uuid.is_empty() && captured.deadline == 0);
        for extra in [
            vec!["--action", "stop"],
            vec!["--uuid", UUID_A],
            vec!["--deadline", "1789109780"],
        ] {
            assert!(
                matches!(parse(&show_argv(&extra)), Err(Refusal::Usage(_))),
                "show must refuse {extra:?}"
            );
        }
    }

    #[test]
    fn pause_is_an_explicit_action_not_an_ordinary_stop_alias() {
        let mut words = argv("confirm", &[]);
        let at = words
            .iter()
            .position(|word| word == "--action")
            .expect("action flag");
        words[at + 1] = PAUSE_ORCHESTRATOR.to_owned();
        let (_, captured) = parse(&words).expect("pause grammar");
        assert_eq!(captured.action, PAUSE_ORCHESTRATOR);
    }

    // ── the root menu's state section ───────────────────────────────────────

    const UUID_A: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";

    fn parsed_meta(uuid: &str, actors: &[&str]) -> super::MetaSource {
        parsed_meta_full(uuid, actors, "", "", "", "")
    }

    fn parsed_meta_full(
        uuid: &str,
        actors: &[&str],
        mode: &str,
        origin: &str,
        work_dir: &str,
        branch: &str,
    ) -> super::MetaSource {
        super::MetaSource::Parsed {
            uuid: uuid.to_owned(),
            actors: actors.iter().map(|actor| (*actor).to_owned()).collect(),
            mode: mode.to_owned(),
            origin: origin.to_owned(),
            work_dir: work_dir.to_owned(),
            branch: branch.to_owned(),
            // Correlation-only: no test drives the owner through this helper.
            meta: Box::default(),
        }
    }

    fn declaration_rows(rows: &[RootRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                RootRow::Declaration(label) => Some(label.as_str()),
                RootRow::Gap(_) => None,
            })
            .collect()
    }

    fn gap_rows(rows: &[RootRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                RootRow::Gap(label) => Some(label.as_str()),
                RootRow::Declaration(_) => None,
            })
            .collect()
    }

    fn cell_rows(rows: &[super::CellRow]) -> Vec<&Vec<String>> {
        rows.iter()
            .filter_map(|row| match row {
                super::CellRow::Cells(cells) => Some(cells),
                super::CellRow::Gap(_) => None,
            })
            .collect()
    }

    fn cell_gaps(rows: &[super::CellRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                super::CellRow::Gap(label) => Some(label.as_str()),
                super::CellRow::Cells(_) => None,
            })
            .collect()
    }

    fn cells_str(cells: &[String]) -> Vec<&str> {
        cells.iter().map(String::as_str).collect()
    }

    fn aligned(rows: &[super::CellRow], caps: &[usize], width: usize) -> Vec<String> {
        super::render_survivors(rows, caps, width)
    }

    fn events(body: &str) -> crate::store::SourceRead {
        crate::store::SourceRead::Ready(body.as_bytes().to_vec())
    }

    /// The identity comparison is the whole guard against a same-name
    /// replacement rendering the other incarnation's declarations.
    #[test]
    fn root_state_rows_require_the_option_uuid_to_match_meta() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let container = concat!(
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"builder","action":"state","ref":"waiting-user","summary":"decide the layout"}"#,
            "\n",
        );
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta("fa4a9b3e-0000-4000-8000-000000000000", &["builder"]),
            &events(container),
            now,
        );
        assert!(
            declaration_rows(&rows).is_empty(),
            "a mismatched incarnation renders no declaration: {rows:?}"
        );
        assert_eq!(
            gap_rows(&rows),
            vec!["state: unavailable (meta: identity mismatch)"]
        );

        // The matching incarnation is the one that renders.
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta(UUID_A, &["builder"]),
            &events(container),
            now,
        );
        let declared = declaration_rows(&rows);
        assert_eq!(declared.len(), 1, "{rows:?}");
        assert!(
            declared[0].starts_with("builder state: waiting-user — decide the layout ("),
            "{declared:?}"
        );
    }

    /// Slice 1's menu renders declaration values generically; the fifth state
    /// must therefore arrive as its OWN word — never dropped, never a fallback.
    #[test]
    fn a_waiting_agent_declaration_renders_its_own_word_in_the_menu() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let container = concat!(
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"builder","action":"state","ref":"waiting-agent","summary":"waiting on colead's gate"}"#,
            "\n",
        );
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta(UUID_A, &["builder"]),
            &events(container),
            now,
        );
        let declared = declaration_rows(&rows);
        assert_eq!(declared.len(), 1, "{rows:?}");
        assert!(
            declared[0].starts_with("builder state: waiting-agent — waiting on colead's gate ("),
            "{declared:?}"
        );
    }

    /// No option at all: no record-derived state, and the action floor is
    /// untouched.
    #[test]
    fn root_without_a_session_uuid_option_draws_the_floor() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        for option in [OptionReading::Vacant, OptionReading::Unknown] {
            let rows = super::root_rows(
                &option,
                &parsed_meta(UUID_A, &["builder"]),
                &events(""),
                now,
            );
            assert!(
                declaration_rows(&rows).is_empty(),
                "{option:?} must not render declarations: {rows:?}"
            );
            assert_eq!(gap_rows(&rows).len(), 1, "{rows:?}");
            let menu = super::select_root(
                "aedev",
                &[],
                &rows,
                None,
                None,
                None,
                stop_only("run-shell -b 'stop'"),
                (200, 60),
            );
            assert!(
                menu.items
                    .iter()
                    .any(|item| item.label == super::FLIP_ROW_LABEL),
                "the floor's Flip row survives: {rows:?}"
            );
            assert!(
                menu.items
                    .iter()
                    .any(|item| matches!(&item.action, crate::tmux::MenuAction::Run(command) if command == "run-shell -b 'stop'")),
                "the floor's Stop row survives"
            );
        }
    }

    /// The quiet event read answers an unreadable container with empty bytes;
    /// a human read must say the gap instead of claiming nobody declared.
    #[test]
    fn root_with_unreadable_events_says_unreadable_never_none_declared() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        for corrupt in [
            crate::store::SourceRead::Invalid("a directory".to_owned()),
            crate::store::SourceRead::Unreadable("permission denied".to_owned()),
        ] {
            let rows = super::root_rows(
                &OptionReading::Set(UUID_A.to_owned()),
                &parsed_meta(UUID_A, &["builder"]),
                &corrupt,
                now,
            );
            let gaps = gap_rows(&rows);
            assert_eq!(gaps.len(), 1, "{rows:?}");
            assert!(
                gaps[0].starts_with("state: unreadable (events: "),
                "the explicit gap names the source and the reason: {gaps:?}"
            );
            assert!(
                !gaps[0].contains("none declared"),
                "an unreadable container is never rendered as an empty one"
            );
        }
    }

    #[test]
    fn root_with_absent_events_says_none_declared() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta(UUID_A, &["builder"]),
            &crate::store::SourceRead::Absent,
            now,
        );
        assert!(declaration_rows(&rows).is_empty(), "{rows:?}");
        assert_eq!(gap_rows(&rows), vec!["state: none declared"]);
    }

    /// A state directory whose meta cannot be read is a correlation gap: no
    /// record-derived state, but the action floor still has to be offered.
    #[test]
    fn root_with_unreadable_meta_keeps_flip_and_stop_and_shows_no_record_state() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &super::MetaSource::Unreadable("unreadable".to_owned()),
            &crate::store::SourceRead::Absent,
            now,
        );
        assert!(declaration_rows(&rows).is_empty(), "{rows:?}");
        assert_eq!(
            gap_rows(&rows),
            vec!["state: unavailable (meta: unreadable)"]
        );
        let menu = super::select_root(
            "aedev",
            &[],
            &rows,
            None,
            None,
            None,
            stop_only("run-shell -b 'stop'"),
            (200, 60),
        );
        let actions: Vec<&str> = menu
            .items
            .iter()
            .filter_map(|item| match &item.action {
                crate::tmux::MenuAction::Run(command) => Some(command.as_str()),
                crate::tmux::MenuAction::Disabled | crate::tmux::MenuAction::Styled(_) => None,
            })
            .collect();
        assert!(
            actions
                .iter()
                .any(|command| command.contains(crate::tmux::MOUSE_DOWN_STATUS_MENU_ACTION)),
            "the Flip row keeps its exact action word: {actions:?}"
        );
        assert!(actions.contains(&"run-shell -b 'stop'"), "{actions:?}");
    }

    /// A duplicated `session_id` is an ambiguous identity, not a first-wins
    /// one: the option could match the first row while the roster and the
    /// events render from a document that says two things.
    #[test]
    fn a_duplicate_session_id_is_ambiguous_and_renders_no_record_state() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let container = concat!(
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"lead","action":"state","ref":"working","summary":"x"}"#,
            "\n",
        );
        for (label, meta) in [
            (
                "equal",
                format!("session_id={UUID_A}\nsession_id={UUID_A}\n"),
            ),
            (
                "conflicting",
                format!("session_id={UUID_A}\nsession_id=fa4a9b3e-0000-4000-8000-000000000000\n"),
            ),
        ] {
            let source = super::MetaSource::from_bytes(meta.as_bytes());
            assert_eq!(
                source,
                super::MetaSource::Unreadable("duplicate identity".to_owned()),
                "{label}: a duplicated identity is ambiguous"
            );
            let rows = super::root_rows(
                &OptionReading::Set(UUID_A.to_owned()),
                &source,
                &events(container),
                now,
            );
            assert!(declaration_rows(&rows).is_empty(), "{label}: {rows:?}");
            assert_eq!(
                gap_rows(&rows),
                vec!["state: unavailable (meta: duplicate identity)"],
                "{label}"
            );
        }
        // The control: the SAME identity in ONE row is parsed and correlated.
        let sole = super::MetaSource::from_bytes(
            format!("session_id={UUID_A}\nseat.main=lead\n").as_bytes(),
        );
        assert!(
            matches!(&sole, super::MetaSource::Parsed { uuid, .. } if uuid == UUID_A),
            "{sole:?}"
        );
        // A bare `session_id` with no `=` is not a row, so it is not a rival.
        let bare =
            super::MetaSource::from_bytes(format!("session_id={UUID_A}\nsession_id\n").as_bytes());
        assert!(matches!(bare, super::MetaSource::Parsed { .. }), "{bare:?}");
    }

    /// The meta node is classified BEFORE any open: a non-regular one is a
    /// named gap, never followed and never blocked on.
    #[test]
    fn a_nonregular_meta_node_is_classified_before_any_open() {
        let dir = std::path::PathBuf::from(format!("/tmp/ae-menu-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::MetaSource::read(&dir), super::MetaSource::Absent);
        let meta = dir.join("meta");
        std::fs::create_dir_all(&meta).unwrap();
        assert_eq!(
            super::MetaSource::read(&dir),
            super::MetaSource::Unreadable("a directory".to_owned())
        );
        std::fs::remove_dir_all(&meta).unwrap();
        let target = dir.join("elsewhere");
        std::fs::write(&target, "session_id=x\n").unwrap();
        std::os::unix::fs::symlink(&target, &meta).unwrap();
        assert_eq!(
            super::MetaSource::read(&dir),
            super::MetaSource::Unreadable("a symlink".to_owned()),
            "a symlink is never followed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── the facts block ─────────────────────────────────────────────────

    /// All four facts from one parsed meta: the mode in the CLI's vocabulary,
    /// the working dir, the origin for a non-local mode, the branch.
    #[test]
    fn facts_draw_mode_dir_source_and_branch_from_the_same_meta() {
        use crate::tmux::OptionReading;
        let facts = super::fact_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta_full(UUID_A, &["lead"], "git", "/repo", "/repo-wt", "feat/menu"),
        );
        assert_eq!(
            facts,
            vec![
                "mode: worktree".to_owned(),
                "dir: /repo-wt".to_owned(),
                "source: /repo".to_owned(),
                "branch: feat/menu".to_owned(),
            ]
        );
        let facts = super::fact_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta_full(UUID_A, &["lead"], "full", "/repo", "/repo-copy", ""),
        );
        assert_eq!(
            facts,
            vec![
                "mode: copy".to_owned(),
                "dir: /repo-copy".to_owned(),
                "source: /repo".to_owned(),
            ]
        );
    }

    /// A missing fact is `unrecorded`, never a guess and never a blank row.
    #[test]
    fn a_missing_fact_prints_unrecorded() {
        use crate::tmux::OptionReading;
        let facts = super::fact_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta_full(UUID_A, &["lead"], "", "", "", ""),
        );
        assert_eq!(
            facts,
            vec!["mode: unrecorded".to_owned(), "dir: unrecorded".to_owned(),]
        );
        // A copy mode with no recorded origin still owns the row.
        let facts = super::fact_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta_full(UUID_A, &["lead"], "full", "", "/repo-copy", ""),
        );
        assert_eq!(
            facts,
            vec![
                "mode: copy".to_owned(),
                "dir: /repo-copy".to_owned(),
                "source: unrecorded".to_owned(),
            ]
        );
        // A fact longer than its budget middle-cuts; it never draws raw.
        let long = "d".repeat(200);
        let facts = super::fact_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta_full(UUID_A, &["lead"], "local", "", &long, ""),
        );
        assert!(
            facts[1].contains("...") && !facts[1].contains(&long),
            "{facts:?}"
        );
    }

    /// `source` exists only for copy/worktree: a local session's origin is
    /// its own dir, and an unrecorded mode says nothing about which kind.
    #[test]
    fn the_source_row_exists_only_for_copy_or_worktree() {
        use crate::tmux::OptionReading;
        for (mode, want) in [
            ("local", false),
            ("", false),
            ("weird", false),
            ("git", true),
            ("full", true),
            ("copy", true),
            ("worktree", true),
        ] {
            let facts = super::fact_rows(
                &OptionReading::Set(UUID_A.to_owned()),
                &parsed_meta_full(UUID_A, &["lead"], mode, "/repo", "/wt", ""),
            );
            assert_eq!(
                facts.iter().any(|fact| fact.starts_with("source: ")),
                want,
                "mode={mode:?}: {facts:?}"
            );
        }
    }

    /// The mode word is the CLI's vocabulary whatever the meta spells, and a
    /// foreign spelling shows the record rather than guessing a kind.
    #[test]
    fn the_mode_word_is_the_cli_vocabulary() {
        assert_eq!(super::mode_cell("local"), "local");
        assert_eq!(super::mode_cell("git"), "worktree");
        assert_eq!(super::mode_cell("full"), "copy");
        assert_eq!(super::mode_cell("copy"), "copy");
        assert_eq!(super::mode_cell("worktree"), "worktree");
        assert_eq!(super::mode_cell(""), "unrecorded");
        assert_eq!(super::mode_cell("weird"), "weird");
    }

    /// Facts are record-derived: under a failed correlation they render
    /// nothing, and the states gap is the whole explanation.
    #[test]
    fn facts_render_nothing_without_a_proven_correlation() {
        use crate::tmux::OptionReading;
        let meta = parsed_meta_full(UUID_A, &["lead"], "git", "/repo", "/wt", "b");
        assert!(
            super::fact_rows(&OptionReading::Vacant, &meta).is_empty(),
            "no option, no facts"
        );
        assert!(
            super::fact_rows(
                &OptionReading::Set("fa4a9b3e-0000-4000-8000-000000000000".to_owned()),
                &meta
            )
            .is_empty(),
            "a mismatched incarnation's facts must not render"
        );
        assert!(
            super::fact_rows(
                &OptionReading::Set(UUID_A.to_owned()),
                &super::MetaSource::Absent
            )
            .is_empty(),
            "no meta, no facts"
        );
    }

    /// The facts come off the same bytes as the roster and the identity: one
    /// read, one parse, no second open.
    #[test]
    fn from_bytes_carries_the_facts_beside_the_roster() {
        let source = super::MetaSource::from_bytes(
            format!(
                "session_id={UUID_A}\nmode=git\norigin=/repo\nwork_dir=/wt\nbranch=feat/x\nseat.main=lead\n"
            )
            .as_bytes(),
        );
        let super::MetaSource::Parsed {
            mode,
            origin,
            work_dir,
            branch,
            actors,
            ..
        } = source
        else {
            panic!("the bytes parse");
        };
        assert_eq!(mode, "git");
        assert_eq!(origin, "/repo");
        assert_eq!(work_dir, "/wt");
        assert_eq!(branch, "feat/x");
        assert_eq!(actors, vec!["lead".to_owned()]);
        // Absent rows are empty, and a duplicated branch says nothing.
        let bare = super::MetaSource::from_bytes(
            format!("session_id={UUID_A}\nseat.main=lead\n").as_bytes(),
        );
        assert!(
            matches!(
                &bare,
                super::MetaSource::Parsed { mode, origin, work_dir, branch, .. }
                if mode.is_empty() && origin.is_empty() && work_dir.is_empty() && branch.is_empty()
            ),
            "{bare:?}"
        );
        let dup = super::MetaSource::from_bytes(
            format!("session_id={UUID_A}\nbranch=a\nbranch=b\n").as_bytes(),
        );
        assert!(
            matches!(&dup, super::MetaSource::Parsed { branch, .. } if branch.is_empty()),
            "a duplicated branch is ambiguous: {dup:?}"
        );
    }

    // ── the Activity and Memos dialogs ──────────────────────────────────

    fn event(ts: &str, actor: &str, action: &str, extra: &str) -> String {
        format!(r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}"{extra}}}"#)
    }

    /// The curated human kinds, newest first, at most thirty; gaps named.
    #[test]
    fn activity_picks_only_the_human_kinds_newest_first() {
        use crate::tmux::OptionReading;
        // Every shown kind plus excluded records; twelve shown, all kept.
        let fixture = [
            ("lead", "nudge", r#","summary":"x""#),
            ("lead", "state", r#","ref":"w","summary":"a""#),
            ("lead", "done", r#","summary":"s""#),
            ("lead", "goal", r#","summary":"t""#),
            ("lead", "spawn", r#","target":"h","summary":"b""#),
            ("lead", "retire", r#","target":"h""#),
            ("lead", "spawn-failed", r#","summary":"x""#),
            ("lead", "ask", r#","target":"w","ref":"r1","summary":"c""#),
            ("w", "reply", r#","target":"v","ref":"r1","summary":"d""#),
            (
                "lead",
                "review",
                r#","target":"w","ref":"r2","summary":"e""#,
            ),
            ("co", "state", r#","ref":"b","summary":"f""#),
            ("co", "done", r#","summary":"g""#),
            ("co", "goal", r#","summary":"h""#),
            ("w", "nudge", r#","summary":"T""#),
            (
                "lead",
                "relaunch",
                r#","target":"w","summary":"relaunched w (pane %3, slot spawned.0): resumed""#,
            ),
        ];
        let container = fixture
            .iter()
            .map(|r| event("2026-09-17T08:00:00Z", r.0, r.1, r.2))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let set = OptionReading::Set(UUID_A.to_owned());
        let rows = super::activity_cells(&set, &meta, &events(&container), now);
        let shown = cell_rows(&rows);
        let kinds: Vec<&str> = shown.iter().map(|cells| cells[2].as_str()).collect();
        assert_eq!(
            kinds,
            [
                "relaunch", "goal", "done", "state", "review", "reply", "ask", "retire", "spawn",
                "goal", "done", "state"
            ],
            "{shown:?}"
        );
        assert_eq!(
            cells_str(shown[0]),
            [
                "4h",
                "lead",
                "relaunch",
                "w — relaunched w (pane %3, slot spawned.0): resumed"
            ],
            "a relaunch renders as cells"
        );
        assert_eq!(cells_str(shown[3]), ["4h", "co", "state", "b — f"]);
        assert_eq!(shown[6][3], "w r1 — c");
        let wide = event(
            "2026-09-17T08:00:00Z",
            "lead",
            "ask",
            &format!(r#","summary":"{}""#, "y".repeat(200)),
        ) + "\n";
        let rows = super::activity_cells(&set, &meta, &events(&wide), now);
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 200);
        assert_eq!(drawn.len(), 1);
        let text = drawn[0].rsplit('·').next().expect("text column").trim();
        assert!(
            text.ends_with('…') && crate::orchestrator::terminal_cells(text) <= 160,
            "{drawn:?}"
        );
        let bad = super::activity_cells(
            &OptionReading::Set("fa4a9b3e-0000-4000-8000-000000000000".to_owned()),
            &meta,
            &events(""),
            now,
        );
        assert_eq!(
            cell_gaps(&bad),
            vec!["activity: unavailable (meta: identity mismatch)"]
        );
        let bad = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &crate::store::SourceRead::Invalid("a directory".to_owned()),
            now,
        );
        assert_eq!(
            cell_gaps(&bad),
            vec!["activity: unreadable (events: a directory)"]
        );
        let rows = super::activity_cells(&set, &meta, &crate::store::SourceRead::Absent, now);
        assert_eq!(cell_gaps(&rows), vec!["activity: none"]);
    }

    /// A seat move renders beside its sibling relaunch; the kind never clips.
    #[test]
    fn activity_shows_a_reseat() {
        use crate::tmux::OptionReading;
        let fixture = [
            ("lead", "relaunch", r#","target":"w","summary":"resumed""#),
            (
                "human",
                "reseat",
                r#","target":"w","summary":"reseated [from lunam to solx]""#,
            ),
        ];
        let container = fixture
            .iter()
            .map(|r| event("2026-09-17T08:00:00Z", r.0, r.1, r.2))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let set = OptionReading::Set(UUID_A.to_owned());
        let rows = super::activity_cells(&set, &meta, &events(&container), now);
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(
            cells_str(shown[0]),
            ["4h", "human", "reseat", "w — reseated [from lunam to solx]"]
        );
        assert!(
            crate::orchestrator::terminal_cells("reseat") <= super::ACTIVITY_KIND_CELLS,
            "the kind column never clips a curated kind"
        );
    }

    /// The watchdog lifecycle audit renders beside the human kinds.
    #[test]
    fn activity_lists_the_watchdog_lifecycle_audit() {
        use crate::tmux::OptionReading;
        let fixture = [
            ("lead", "nudge", r#","summary":"x""#),
            ("lead", "watchdog-stop", r#","summary":"stopped""#),
            ("w", "watchdog-start", r#","summary":"started (pane %3)""#),
        ];
        let container = fixture
            .iter()
            .map(|r| event("2026-09-17T08:00:00Z", r.0, r.1, r.2))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let set = OptionReading::Set(UUID_A.to_owned());
        let rows = super::activity_cells(&set, &meta, &events(&container), now);
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), 2);
        assert_eq!(
            cells_str(shown[0]),
            ["4h", "w", "watchdog-start", "started (pane %3)"]
        );
        assert_eq!(
            cells_str(shown[1]),
            ["4h", "lead", "watchdog-stop", "stopped"]
        );
    }

    /// ae-driven restarts never flood Activity; human and agent toggles draw.
    #[test]
    fn activity_hides_ae_driven_watchdog_restarts() {
        use crate::tmux::OptionReading;
        let mut fixture = vec![
            ("lead", "watchdog-stop", r#","summary":"stopped""#),
            ("human", "watchdog-start", r#","summary":"started""#),
        ];
        let flood = ("ae:upgrade", "watchdog-stop", r#","summary":"x""#);
        fixture.extend([flood; 12]);
        fixture.push(("co", "state", r#","ref":"b","summary":"f""#));
        fixture.push(("co", "done", r#","summary":"g""#));
        fixture.push(("lead", "state", r#","ref":"c","summary":"h""#));
        let container = fixture
            .iter()
            .map(|r| event("2026-09-17T08:00:00Z", r.0, r.1, r.2))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let set = OptionReading::Set(UUID_A.to_owned());
        let rows = super::activity_cells(&set, &meta, &events(&container), now);
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), 5, "{shown:?}");
        assert!(shown.iter().all(|cells| !cells[1].starts_with("ae:")));
    }

    /// Brief's latest-per-topic: superseded stays out, newest kept.
    #[test]
    fn memos_match_brief_latest_per_topic_newest_first() {
        use crate::tmux::OptionReading;
        use std::fmt::Write as _;
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let mut file = String::from("2026-09-17T08:00:00Z\tcl:lead\tdecision\told\n");
        for h in 1..10 {
            let _ = writeln!(file, "2026-09-17T{h:02}:00:00Z\tcl:lead\tt{h}\tw{h}");
        }
        file.push_str("2026-09-17T10:00:00Z\tcl:lead\tdecision\tnew\n");
        file.push_str("2026-09-17T11:00:00Z\tcl:lead\tparking\tresume here: x\n");
        let ready = |b: &[u8]| crate::store::SourceRead::Ready(b.to_vec());
        let set = OptionReading::Set(UUID_A.to_owned());
        let rows = super::memo_cells(&set, &meta, &ready(file.as_bytes()), now);
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), 11, "{rows:?}");
        assert_eq!(cells_str(shown[0]), ["1h", "parking", "resume here: x"]);
        assert_eq!(cells_str(shown[1]), ["2h", "decision", "new"]);
        assert!(!shown.iter().any(|cells| cells[2] == "old"), "{shown:?}");
        assert!(shown.iter().any(|cells| cells[1] == "t1"), "{shown:?}");
        let rows = super::memo_cells(&set, &meta, &ready(b""), now);
        assert_eq!(cell_gaps(&rows), vec!["memos: none"]);
    }

    /// A short client drops the OLDEST rows first; Close always survives.
    #[test]
    fn the_dialog_degrades_oldest_first_and_always_closes() {
        let rows: Vec<RootRow> = (0..10)
            .map(|index| RootRow::Declaration(format!("row {index}")))
            .collect();
        let (_, full_rows) = menu_budget(&super::select_dialog("Activity", &rows, 200, 60));
        let menu = super::select_dialog("Activity", &rows, 200, full_rows - 5);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            ["row 0", "row 1", "row 2", "row 3", "row 4", "", "Close"]
        );
        let menu = super::select_dialog("Activity", &rows, 4, 2);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["row 0", "", "Close"], "never refuses: {labels:?}");
    }

    /// Thirty kept, newest first; the thirty-first oldest record drops out.
    #[test]
    fn activity_keeps_thirty_newest_records() {
        use crate::tmux::OptionReading;
        let container = (0..35)
            .map(|n| {
                event(
                    "2026-09-17T08:00:00Z",
                    "lead",
                    "done",
                    &format!(r#","summary":"s{n:02}""#),
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), 30, "{shown:?}");
        assert_eq!(shown[0][3], "s34", "newest first");
        assert_eq!(shown[29][3], "s05", "s00..s04 dropped");
    }

    /// Thirty topics kept, newest first; older topics drop out.
    #[test]
    fn memos_keep_thirty_newest_topics() {
        use crate::tmux::OptionReading;
        use std::fmt::Write as _;
        let mut file = String::new();
        for n in 0..35 {
            let _ = writeln!(file, "2026-09-17T08:{n:02}:00Z\tcl:lead\tt{n:02}\tw{n:02}");
        }
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::memo_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &crate::store::SourceRead::Ready(file.into_bytes()),
            now,
        );
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), 30, "{shown:?}");
        assert_eq!(shown[0][1], "t34", "newest first");
        assert_eq!(shown[29][1], "t05", "t00..t04 dropped");
    }

    /// Every column starts at the same cell index in every row; age hugs the
    /// right (short ages lead with a space), the rest hug the left.
    #[test]
    fn aligned_columns_share_cell_index() {
        use crate::tmux::OptionReading;
        let container = [
            event("x", "co", "done", r#","summary":"u""#),
            event(
                "2026-09-17T00:00:00Z",
                "longactorname",
                "watchdog-start",
                r#","summary":"t""#,
            ),
            event("2026-09-17T11:59:00Z", "lead", "done", r#","summary":"s""#),
        ]
        .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 200);
        assert_eq!(drawn.len(), 3);
        let starts = |label: &str| {
            let mut at = Vec::new();
            let mut index = 0;
            for (n, part) in label.split('·').enumerate() {
                if n > 0 {
                    at.push(index);
                }
                index += crate::orchestrator::terminal_cells(part) + 3;
            }
            at
        };
        assert_eq!(starts(&drawn[0]), starts(&drawn[1]), "{drawn:?}");
        assert_eq!(starts(&drawn[1]), starts(&drawn[2]), "{drawn:?}");
        assert!(drawn[1].starts_with("12h "), "longest age fills: {drawn:?}");
        assert!(
            drawn[0].starts_with(" 1m ·"),
            "short age pads left: {drawn:?}"
        );
        assert!(
            drawn[2].starts_with("  - ·"),
            "unknown age pads with the column: {drawn:?}"
        );
    }

    /// A state text's product `—` costs bytes tmux counts but cells do not:
    /// 9 cells fit a 9-byte room while 11 bytes do not, and the old
    /// cell-counted budget drew the over-wide label (age first under tmux's
    /// tail trim). The text column shrinks until padded BYTES fit; the short
    /// row still aligns in cells.
    #[test]
    fn state_em_dash_text_fits_bytes_not_cells() {
        use crate::tmux::OptionReading;
        let container = format!(
            "{}\n{}\n",
            event(
                "2026-09-17T11:58:00Z",
                "al",
                "state",
                r#","ref":"ref","summary":"why""#
            ),
            event("2026-09-17T11:57:00Z", "al", "done", r#","target":"t""#),
        );
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["al"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        // Fixed 2+2+5 bytes, separators 12: room 9 at width 34.
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 34);
        assert_eq!(drawn.len(), 2, "{drawn:?}");
        for label in &drawn {
            assert!(
                label.len() <= 30,
                "label bytes fit the allowance: {drawn:?}"
            );
        }
        assert_eq!(
            crate::orchestrator::terminal_cells(&drawn[0]),
            crate::orchestrator::terminal_cells(&drawn[1]),
            "rows align in cells: {drawn:?}"
        );
        let state = drawn
            .iter()
            .find(|label| label.contains("state"))
            .expect("state row");
        assert_eq!(state, "2m · al · state · ref …", "{drawn:?}");
        let done = drawn
            .iter()
            .find(|label| label.contains("done"))
            .expect("done row");
        assert!(
            done.ends_with("t    "),
            "short text pads to the width: {drawn:?}"
        );
    }

    /// The referenced-event joiner at a tight fit: `tgt r7 — why` is 12 cells
    /// and 14 bytes, room 13, so the column clips to 9 cells / 13 bytes and
    /// the label lands exactly on the allowance. Widths 10–12 all overrun
    /// (11 is worse than unclipped: the `…` lands past the `—`), 9 fits.
    #[test]
    fn referenced_event_text_clips_to_exact_byte_fit() {
        use crate::tmux::OptionReading;
        let container = format!(
            "{}\n",
            event(
                "2026-09-17T11:58:00Z",
                "al",
                "ask",
                r#","target":"tgt","ref":"r7","summary":"why""#
            ),
        );
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["al"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        // Fixed 2+2+3 bytes, separators 12: room 13 at width 36.
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 36);
        assert_eq!(drawn, vec!["2m · al · ask · tgt r7 —…"], "{drawn:?}");
        assert_eq!(
            drawn[0].len(),
            32,
            "label lands on the allowance: {drawn:?}"
        );
    }

    /// The text-column cap must not mint bytes it never reserved: a 99-cell text
    /// carrying one product `—` (101 bytes) in a 99-byte room, and the pure
    /// ASCII 200-in-101 case beside it — both shrink past the ellipsis cost
    /// instead of drawing 2 bytes over.
    #[test]
    fn text_cap_boundary_reserves_ellipsis_bytes() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["al"]);
        let render = |container: &str, width: usize| {
            let rows = super::activity_cells(
                &OptionReading::Set(UUID_A.to_owned()),
                &meta,
                &events(container),
                now,
            );
            aligned(&rows, super::ACTIVITY_FIXED_CAPS, width)
        };
        // "t — " + 95 cells: 99 cells, 101 bytes. Fixed 2+2+4, separators 12:
        // room 99 at width 123.
        let container = format!(
            "{}\n",
            event(
                "2026-09-17T11:58:00Z",
                "al",
                "done",
                &format!(r#","target":"t","summary":"{}""#, "y".repeat(95)),
            ),
        );
        let drawn = render(&container, 123);
        assert_eq!(drawn.len(), 1, "{drawn:?}");
        assert_eq!(
            drawn[0].len(),
            119,
            "label lands on the allowance: {drawn:?}"
        );
        let text = drawn[0]
            .rsplit(super::DIALOG_COLUMN_SEP)
            .next()
            .expect("text field");
        assert!(text.starts_with("t — "), "head kept: {drawn:?}");
        assert!(text.ends_with("…"), "clipped, not whole: {drawn:?}");
        assert_eq!(crate::orchestrator::terminal_cells(text), 95, "{drawn:?}");
        // Pure ASCII: 200 cells in a 101-byte room (width 125) clips to 98
        // cells + `…` = 101 bytes, not 99 cells + `…` = 102.
        let container = format!(
            "{}\n",
            event(
                "2026-09-17T11:58:00Z",
                "al",
                "done",
                &format!(r#","summary":"{}""#, "x".repeat(200)),
            ),
        );
        let drawn = render(&container, 125);
        assert_eq!(drawn.len(), 1, "{drawn:?}");
        assert_eq!(
            drawn[0].len(),
            121,
            "label lands on the allowance: {drawn:?}"
        );
        let text = drawn[0]
            .rsplit(super::DIALOG_COLUMN_SEP)
            .next()
            .expect("text field");
        assert_eq!(text, format!("{}…", "x".repeat(98)), "{drawn:?}");
    }

    /// An over-cap actor clips with `…` and the kind column still aligns.
    #[test]
    fn over_cap_actor_clips_with_ellipsis() {
        use crate::tmux::OptionReading;
        let container = [
            event(
                "2026-09-17T08:00:00Z",
                "averylongactornameovercap",
                "done",
                r#","summary":"s""#,
            ),
            event("2026-09-17T08:00:00Z", "co", "done", r#","summary":"t""#),
        ]
        .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 200);
        let actor: Vec<&str> = drawn[1].split('·').map(str::trim).collect();
        assert_eq!(actor[1].chars().count(), 16, "{drawn:?}");
        assert!(actor[1].ends_with('…'), "{drawn:?}");
        assert_eq!(actor[2], "done", "later columns align: {drawn:?}");
        let short: Vec<&str> = drawn[0].split('·').map(str::trim).collect();
        assert_eq!(short[1], "co");
        assert_eq!(short[2], "done");
    }

    /// Multibyte text sanitizes to `?`, so alignment never shifts by bytes.
    #[test]
    fn multibyte_text_keeps_alignment() {
        use crate::tmux::OptionReading;
        let container = [
            event(
                "2026-09-17T08:00:00Z",
                "lead",
                "done",
                r#","summary":"a🎉中b""#,
            ),
            event("2026-09-17T08:00:00Z", "co", "done", r#","summary":"xy""#),
        ]
        .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 200);
        let col =
            |label: &str, n: usize| label.split('·').nth(n).expect("column").trim().to_owned();
        assert_eq!(col(&drawn[1], 3), "a??b", "{drawn:?}");
        let width = |label: &str| crate::orchestrator::terminal_cells(label);
        assert_eq!(width(&drawn[0]), width(&drawn[1]), "{drawn:?}");
    }

    /// A column empty in every row takes no width and no separator.
    #[test]
    fn empty_text_column_takes_no_width() {
        use crate::tmux::OptionReading;
        let container = [
            event("2026-09-17T08:00:00Z", "lead", "done", ""),
            event("2026-09-17T08:00:00Z", "co", "done", ""),
        ]
        .join("\n")
            + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 200);
        assert_eq!(drawn.len(), 2);
        for label in &drawn {
            assert_eq!(label.matches('·').count(), 2, "{drawn:?}");
            assert!(!label.ends_with([' ', '·']), "{drawn:?}");
        }
    }

    /// Memo cells carry brief's topic lines byte for byte: topic, text, order.
    #[test]
    fn memo_cells_match_brief_bytes() {
        use crate::tmux::OptionReading;
        let file = concat!(
            "2026-09-17T08:00:00Z\tcl:lead\tdecision\told\n",
            "2026-09-17T10:00:00Z\tcl:lead\tdecision\tnew\n",
            "2026-09-17T11:00:00Z\tcl:lead\tparking\tresume here: x\n",
        );
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let expected = crate::brief::topic_lines(file.as_bytes(), now, None);
        let rows = super::memo_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &crate::store::SourceRead::Ready(file.as_bytes().to_vec()),
            now,
        );
        let shown = cell_rows(&rows);
        assert_eq!(shown.len(), expected.len());
        for (cells, line) in shown.iter().zip(expected.iter()) {
            assert_eq!(cells[1], line.topic);
            assert_eq!(cells[2], line.text);
            assert_eq!(cells[0], crate::brief::age(line.age_secs));
        }
    }

    /// Widths come from the SURVIVORS: a dropped long actor pads nothing.
    #[test]
    fn aligned_widths_come_from_survivors() {
        use crate::tmux::OptionReading;
        let mut fixture = vec![event(
            "2026-09-17T08:00:00Z",
            "averylongactornameovercap",
            "done",
            r#","summary":"old""#,
        )];
        for n in 1..10 {
            fixture.push(event(
                "2026-09-17T08:00:00Z",
                "co",
                "done",
                &format!(r#","summary":"n{n}""#),
            ));
        }
        let container = fixture.join("\n") + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        assert_eq!(cell_rows(&rows).len(), 10);
        let menu =
            super::select_aligned_dialog("Activity", &rows, super::ACTIVITY_FIXED_CAPS, 200, 9);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels.len(), 6, "four survivors plus separator and Close");
        let kind_at = |label: &str| {
            let head: String = label.split('·').take(2).collect();
            crate::orchestrator::terminal_cells(&head) + 3
        };
        assert!(
            labels[..4]
                .iter()
                .all(|label| kind_at(label) == kind_at(labels[0])),
            "{labels:?}"
        );
        assert!(
            !labels[..4].iter().any(|label| label.contains('…')),
            "no survivor clips: {labels:?}"
        );
    }

    /// A wide client gets a wide text column; a narrow one still draws Close.
    #[test]
    fn text_takes_the_remaining_budget() {
        use crate::tmux::OptionReading;
        let summary = "z".repeat(200);
        let container = event(
            "2026-09-17T08:00:00Z",
            "lead",
            "done",
            &format!(r#","summary":"{summary}""#),
        ) + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 296);
        let text = drawn[0].rsplit('·').next().expect("text column").trim();
        assert_eq!(crate::orchestrator::terminal_cells(text), 160, "{drawn:?}");
        let menu =
            super::select_aligned_dialog("Activity", &rows, super::ACTIVITY_FIXED_CAPS, 40, 60);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels.last(), Some(&"Close"), "{labels:?}");
        let text = labels[0].rsplit('·').next().expect("text column").trim();
        assert!(
            crate::orchestrator::terminal_cells(text) < 100,
            "narrow client clips harder: {labels:?}"
        );
    }

    /// Per-roster provenance: two actors' declarations must stay
    /// distinguishable, so each row names its declaring actor.
    #[test]
    fn every_declaration_row_names_its_own_actor() {
        use crate::tmux::OptionReading;
        let now = crate::time::Timestamp::now();
        let container = concat!(
            r#"{"ts":"2026-09-13T08:00:00Z","actor":"builder","action":"state","ref":"blocked","summary":"one"}"#,
            "\n",
            r#"{"ts":"2026-09-13T08:00:01Z","actor":"lead","action":"state","ref":"working","summary":"two"}"#,
            "\n",
        );
        let rows = super::root_rows(
            &OptionReading::Set(UUID_A.to_owned()),
            &parsed_meta(UUID_A, &["builder", "lead"]),
            &events(container),
            now,
        );
        let labels = declaration_rows(&rows);
        assert_eq!(labels.len(), 2, "{rows:?}");
        assert!(
            labels
                .iter()
                .any(|label| label.starts_with("builder state: blocked — one (")),
            "{labels:?}"
        );
        assert!(
            labels
                .iter()
                .any(|label| label.starts_with("lead state: working — two (")),
            "{labels:?}"
        );
    }

    /// Padding counts terminal cells, not bytes: a 2-cell CJK word pads to
    /// the cell width on both sides.
    #[test]
    fn pad_counts_cells_not_bytes() {
        let cells = crate::orchestrator::terminal_cells;
        assert_eq!(cells(&super::pad_column("日本", 6, false)), 6);
        assert_eq!(cells(&super::pad_column("日本", 6, true)), 6);
        assert_eq!(super::pad_column("日本", 6, false), "日本  ");
        assert_eq!(super::pad_column("日本", 6, true), "  日本");
    }

    /// Labels never exceed tmux's byte allowance: at 40 wide with a maxed
    /// topic and long text, every label fits 36 bytes and the age stays whole
    /// — tmux's tail-keeping trim must never see these rows.
    #[test]
    fn narrow_labels_fit_tmux_byte_budget_with_complete_age() {
        use crate::tmux::OptionReading;
        let text = format!("MEM7{}", "z".repeat(196));
        let file = format!("2026-09-17T07:00:00Z\tcl:lead\taverylongtopicname7\t{text}\n");
        let now = crate::time::Timestamp::parse("2026-09-19T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::memo_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&file),
            now,
        );
        let drawn = aligned(&rows, super::MEMO_FIXED_CAPS, 40);
        assert!(drawn.iter().all(|label| label.len() <= 36), "{drawn:?}");
        assert!(drawn[0].starts_with("2d · "), "{drawn:?}");
    }

    /// When the fixed part alone overflows the byte budget, whole columns go
    /// — age first, then kind — until it fits: never a truncated number.
    #[test]
    fn overflowing_fixed_columns_omit_until_fit() {
        use crate::tmux::OptionReading;
        let container = event(
            "2026-09-17T08:00:00Z",
            "averylongactornameovercap",
            "watchdog-start",
            r#","summary":"s""#,
        ) + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 40);
        assert!(drawn.iter().all(|label| label.len() <= 36), "{drawn:?}");
        assert!(
            drawn[0].starts_with("averylongactorn… · watchdog-start"),
            "{drawn:?}"
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 38);
        assert!(drawn.iter().all(|label| label.len() <= 34), "{drawn:?}");
        assert!(drawn[0].starts_with("averylongactorn… · s"), "{drawn:?}");
    }

    /// Unknown age renders a visible `-`, never blank and never starting the
    /// label: the age column holds 2 cells so tmux cannot take it for a marker.
    #[test]
    fn unknown_age_renders_a_visible_dash() {
        use crate::tmux::OptionReading;
        let container = event("x", "co", "done", r#","summary":"t""#) + "\n";
        let now = crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses");
        let meta = parsed_meta(UUID_A, &["lead"]);
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 120);
        assert!(drawn[0].starts_with(" - · "), "{drawn:?}");
    }

    // ── the Board dialog ─────────────────────────────────────────────────

    /// Synthetic transcript ids, invented here: never a real store.
    const BOARD_CURRENT: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";
    const BOARD_PRIOR: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";

    /// One planted board session: a meta naming a claude store, plus the
    /// store. The caller removes the scratch root.
    struct BoardRig {
        root: std::path::PathBuf,
        dir: std::path::PathBuf,
        store: std::path::PathBuf,
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "a test: plants its own scratch session and store"
    )]
    fn board_rig(tag: &str, session: &str) -> BoardRig {
        let root = std::env::temp_dir().join(format!("ae-menuboard-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("sessions").join(session);
        let store = root.join("store");
        std::fs::create_dir_all(store.join("projects").join("work")).expect("store dir");
        std::fs::create_dir_all(&dir).expect("session dir");
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession_id={UUID_A}\nseat.main=lead\n\
                 harness_session.main={BOARD_CURRENT}\nagent_bin.main=claude\n\
                 config_home.main={}\n",
                store.display()
            ),
        )
        .expect("meta");
        BoardRig { root, dir, store }
    }

    /// One synthetic claude user record appended to `id`'s transcript.
    #[allow(
        clippy::disallowed_methods,
        reason = "a test: appends to its own scratch transcript"
    )]
    fn plant_turn(rig: &BoardRig, id: &str, ts: &str, content: &str) {
        use std::io::Write as _;
        let path = rig
            .store
            .join("projects")
            .join("work")
            .join(format!("{id}.jsonl"));
        let escaped = content
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        let line = format!(
            "{{\"type\":\"user\",\"timestamp\":\"{ts}\",\"message\":{{\"role\":\"user\",\"content\":\"{escaped}\"}}}}\n"
        );
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .expect("transcript");
        file.write_all(line.as_bytes()).expect("turn");
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "a test: removes its own scratch dir"
    )]
    fn remove_rig(rig: &BoardRig) {
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    fn board_now() -> crate::time::Timestamp {
        crate::time::Timestamp::parse("2026-09-17T12:00:00Z").expect("now parses")
    }

    fn board_rows(rig: &BoardRig, session: &str) -> super::BoardRows {
        use crate::tmux::OptionReading;
        super::board_cells(
            session,
            &rig.dir,
            None,
            &OptionReading::Set(UUID_A.to_owned()),
            &super::MetaSource::read(&rig.dir),
            board_now(),
        )
    }

    /// A clipped body always carries its marker; a body that fits carries
    /// none; a width-clipped one-liner carries the horizontal mark and never
    /// claims dropped lines.
    #[test]
    fn board_preview_marks_dropped_lines_and_never_bare() {
        assert_eq!(super::compose_preview("short", "", 30), "short");
        assert_eq!(
            super::compose_preview("head", "… +3 lines", 30),
            "head… +3 lines"
        );
        let one_line = super::compose_preview(&"w".repeat(50), "", 30);
        assert!(one_line.ends_with('…'), "{one_line:?}");
        assert!(!one_line.contains("lines"), "{one_line:?}");
        // A count that cannot survive whole degrades to a bare width mark,
        // never a partial number; at exactly tail-plus-one it still fits.
        assert_eq!(
            super::compose_preview(&"w".repeat(40), "… +12 lines", 4),
            "…"
        );
        assert_eq!(
            super::compose_preview(&"w".repeat(40), "… +12 lines", 11),
            "… +12 lines"
        );
        let both = super::compose_preview(&"w".repeat(50), "… +3 lines", 30);
        assert!(both.ends_with("… +3 lines"), "{both:?}");
        assert!(both.starts_with('w'), "{both:?}");
    }

    /// The marker's room is reserved through the FINAL fit: at the boundary
    /// the composed cell lands exactly on the width, the count survives, and
    /// the multibyte mark costs its two extra bytes and no more.
    #[test]
    fn board_preview_reserves_marker_room_at_a_multibyte_boundary() {
        let cells = crate::orchestrator::terminal_cells;
        // Tail ` +12 lines` is 10 cells; room 9 at width 20, so the head clips.
        let composed = super::compose_preview(&"w".repeat(40), "… +12 lines", 20);
        assert_eq!(cells(&composed), 20, "{composed:?}");
        assert!(composed.ends_with("… +12 lines"), "{composed:?}");
        assert_eq!(composed.len(), 22, "20 cells plus the mark's 2 bytes");
        // A fitting head keeps every cell and still carries the count.
        let composed = super::compose_preview("ok", "… +2 lines", 30);
        assert_eq!(composed, "ok… +2 lines");
        assert_eq!(cells(&composed), 12, "{composed:?}");
    }

    /// A narrow full render degrades the count to a bare width mark: the
    /// turn row carries no `+` at all, and the exact `…` proves the narrow
    /// path was taken rather than the pin passing vacuously on a full mark.
    #[test]
    fn board_narrow_render_never_shows_a_partial_count() {
        let rig = board_rig("narrowcount", "s");
        let body = (0..13_u32)
            .map(|n| format!("line {n:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        plant_turn(&rig, BOARD_CURRENT, "2026-09-17T09:00:00Z", &body);
        let board = board_rows(&rig, "s");
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 30, 60);
        let turn = menu
            .items
            .iter()
            .find(|item| !item.label.is_empty() && item.label != "Close")
            .expect("turn row");
        let text = turn.label.rsplit('·').next().expect("text column").trim();
        assert_eq!(text, "…", "bounded omission, not a partial count");
        remove_rig(&rig);
    }

    /// Newest first, newest thirty, through `collect` alone: 33 planted turns
    /// draw 30 with the oldest three gone and timestamp order intact.
    #[test]
    fn board_cells_list_the_newest_thirty_turns_newest_first() {
        let rig = board_rig("order", "s");
        for n in 0..33_u32 {
            plant_turn(
                &rig,
                BOARD_CURRENT,
                &format!("2026-09-17T{:02}:00:00Z", n / 3),
                &format!("turn {n:02}"),
            );
        }
        let board = board_rows(&rig, "s");
        assert!(board.gaps.is_empty(), "{:?}", board.gaps);
        assert_eq!(board.turns.len(), 30);
        let firsts: Vec<&str> = board.turns.iter().map(|turn| turn[2].as_str()).collect();
        assert_eq!(firsts[0], "turn 32");
        assert_eq!(firsts[29], "turn 03");
        assert!(
            !firsts
                .iter()
                .any(|first| ["turn 00", "turn 01", "turn 02"].contains(first)),
            "{firsts:?}"
        );
        remove_rig(&rig);
    }

    /// Predecessors render with a visible generation label; the current
    /// conversation carries none.
    #[test]
    fn board_cells_label_predecessor_generations() {
        use std::io::Write as _;
        let rig = board_rig("prior", "s");
        plant_turn(&rig, BOARD_CURRENT, "2026-09-17T09:00:00Z", "present words");
        plant_turn(&rig, BOARD_PRIOR, "2026-09-16T09:00:00Z", "earlier words");
        let mut meta = std::fs::OpenOptions::new()
            .append(true)
            .open(rig.dir.join("meta"))
            .expect("meta");
        writeln!(meta, "harness_session_prior.main={BOARD_PRIOR}").expect("prior row");
        let board = board_rows(&rig, "s");
        let seats: Vec<(&str, &str)> = board
            .turns
            .iter()
            .map(|turn| (turn[1].as_str(), turn[2].as_str()))
            .collect();
        assert!(seats.contains(&("lead", "present words")), "{seats:?}");
        assert!(
            seats.contains(&("lead prior 1", "earlier words")),
            "{seats:?}"
        );
        remove_rig(&rig);
    }

    /// A long valid worker name keeps its suffix whole: the name clips to
    /// the room `prior n` leaves, at collection and at a wide render alike.
    #[test]
    fn board_long_worker_name_keeps_its_prior_suffix() {
        use crate::tmux::OptionReading;
        let rig = board_rig("longseat", "s");
        std::fs::write(
            rig.dir.join("meta"),
            format!(
                "schema=2\nsession_id={UUID_A}\nseat.main=terminal-isolation-r2\n\
                 harness_session.main={BOARD_CURRENT}\nagent_bin.main=claude\n\
                 config_home.main={}\nharness_session_prior.main={BOARD_PRIOR}\n",
                rig.store.display()
            ),
        )
        .expect("long meta");
        plant_turn(&rig, BOARD_CURRENT, "2026-09-17T09:00:00Z", "present words");
        plant_turn(&rig, BOARD_PRIOR, "2026-09-16T09:00:00Z", "earlier words");
        let board = super::board_cells(
            "s",
            &rig.dir,
            None,
            &OptionReading::Set(UUID_A.to_owned()),
            &super::MetaSource::read(&rig.dir),
            board_now(),
        );
        let prior = board
            .turns
            .iter()
            .find(|turn| turn[2] == "earlier words")
            .expect("prior turn");
        assert!(prior[1].contains("prior 1"), "{:?}", prior[1]);
        assert_eq!(crate::orchestrator::terminal_cells(&prior[1]), 16);
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 60);
        assert!(
            menu.items.iter().any(|item| item.label.contains("prior 1")),
            "suffix survives the wide render"
        );
        remove_rig(&rig);
    }

    /// The clicked session only: a second session's turns never render.
    #[test]
    fn board_cells_render_only_the_clicked_session() {
        let rig = board_rig("clicked", "s");
        let other = board_rig("other", "o");
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:00:00Z",
            "clicked words here",
        );
        plant_turn(
            &other,
            BOARD_CURRENT,
            "2026-09-17T09:30:00Z",
            "foreign words here",
        );
        let board = board_rows(&rig, "s");
        let joined = board
            .turns
            .iter()
            .map(|turn| turn.join(" "))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("clicked words here"), "{joined:?}");
        assert!(!joined.contains("foreign words here"), "{joined:?}");
        remove_rig(&rig);
        remove_rig(&other);
    }

    /// A uuid mismatch floors with the named gap and renders no turn.
    #[test]
    fn board_uuid_mismatch_floors_with_the_named_gap() {
        use crate::tmux::OptionReading;
        let rig = board_rig("mismatch", "s");
        plant_turn(&rig, BOARD_CURRENT, "2026-09-17T09:00:00Z", "hidden words");
        let board = super::board_cells(
            "s",
            &rig.dir,
            None,
            &OptionReading::Set("2b4e28ba-2fa1-11d2-883f-0016d3cc4322".to_owned()),
            &parsed_meta(UUID_A, &["lead"]),
            board_now(),
        );
        assert!(board.turns.is_empty());
        assert_eq!(
            board.gaps,
            ["board: unavailable (meta: identity mismatch)".to_owned()]
        );
        remove_rig(&rig);
    }

    /// Replacement after correlation cannot swap the rows: the owner reads
    /// the held snapshot, so the correlated turns render and the file's new
    /// incarnation contributes nothing — no spurious floor either.
    #[test]
    fn board_replacement_after_correlation_keeps_the_held_snapshot() {
        use crate::tmux::OptionReading;
        let rig = board_rig("heldsnap", "s");
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:00:00Z",
            "held incarnation words",
        );
        plant_turn(
            &rig,
            BOARD_PRIOR,
            "2026-09-16T09:00:00Z",
            "foreign incarnation words",
        );
        let held = super::MetaSource::read(&rig.dir);
        std::fs::write(
            rig.dir.join("meta"),
            format!(
                "schema=2\nsession_id=2b4e28ba-2fa1-11d2-883f-0016d3cc4322\nseat.main=lead\n\
                 harness_session.main={BOARD_PRIOR}\nagent_bin.main=claude\n\
                 config_home.main={}\n",
                rig.store.display()
            ),
        )
        .expect("replaced meta");
        let board = super::board_cells(
            "s",
            &rig.dir,
            None,
            &OptionReading::Set(UUID_A.to_owned()),
            &held,
            board_now(),
        );
        assert!(board.gaps.is_empty(), "{:?}", board.gaps);
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 60);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert!(
            labels
                .iter()
                .any(|label| label.contains("held incarnation")),
            "the held snapshot renders: {labels:?}"
        );
        assert!(
            !labels
                .iter()
                .any(|label| label.contains("foreign incarnation")),
            "the replacement contributes nothing: {labels:?}"
        );
        remove_rig(&rig);
    }

    /// The ladder drops turn rows before coverage rows: a short client loses
    /// the oldest turns while every gap survives.
    #[test]
    fn board_ladder_drops_turns_before_coverage() {
        use std::io::Write as _;
        let rig = board_rig("ladder", "s");
        for n in 0..10_u32 {
            plant_turn(
                &rig,
                BOARD_CURRENT,
                &format!("2026-09-17T08:{n:02}:00Z"),
                &format!("ladder {n:02}"),
            );
        }
        // A prior with no transcript: one coverage gap beside the turns.
        let mut meta = std::fs::OpenOptions::new()
            .append(true)
            .open(rig.dir.join("meta"))
            .expect("meta");
        writeln!(meta, "harness_session_prior.main={BOARD_PRIOR}").expect("prior row");
        let board = board_rows(&rig, "s");
        assert_eq!(board.gaps.len(), 1);
        let full = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 60);
        let (_, full_rows) = menu_budget(&full);
        let short = super::select_board_dialog(
            "Board",
            &board,
            super::BOARD_FIXED_CAPS,
            200,
            full_rows - 4,
        );
        let labels: Vec<&str> = short.items.iter().map(|item| item.label.as_str()).collect();
        assert!(
            labels.iter().any(|label| label.contains("predecessor 1")),
            "coverage survives: {labels:?}"
        );
        assert!(
            labels.iter().any(|label| label.contains("ladder 09")),
            "newest turn survives: {labels:?}"
        );
        assert!(
            !labels.iter().any(|label| label.contains("ladder 00")),
            "oldest turns drop first: {labels:?}"
        );
        // Priority, not just survival: one row over budget drops the oldest
        // turn while the gap stays — a gaps-first ladder would do the reverse.
        let tight = super::select_board_dialog(
            "Board",
            &board,
            super::BOARD_FIXED_CAPS,
            200,
            full_rows - 1,
        );
        let labels: Vec<&str> = tight.items.iter().map(|item| item.label.as_str()).collect();
        assert!(
            labels.iter().any(|label| label.contains("predecessor 1")),
            "the gap survives a one-row cut: {labels:?}"
        );
        assert!(
            !labels.iter().any(|label| label.contains("ladder 00")),
            "the oldest turn pays for it: {labels:?}"
        );
        remove_rig(&rig);
    }

    /// Where coverage alone cannot fit, an explicit summary with its count
    /// survives in place of the individual gap rows.
    #[test]
    fn board_ladder_summarizes_coverage_when_gaps_alone_overflow() {
        use std::io::Write as _;
        let rig = board_rig("summary", "s");
        plant_turn(&rig, BOARD_CURRENT, "2026-09-17T09:00:00Z", "kept words");
        let mut meta = std::fs::OpenOptions::new()
            .append(true)
            .open(rig.dir.join("meta"))
            .expect("meta");
        writeln!(
            meta,
            "harness_session_prior.main={BOARD_PRIOR},0199c0de-cccc-4890-abcd-ef0123456789"
        )
        .expect("prior rows");
        let board = board_rows(&rig, "s");
        assert_eq!(board.gaps.len(), 2, "{:?}", board.gaps);
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 5);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert!(
            labels
                .iter()
                .any(|label| label.contains("coverage: +2 notes (partial board)")),
            "summary with its count: {labels:?}"
        );
        assert!(
            !labels
                .iter()
                .any(|label| label.contains("transcript not found")),
            "individual gaps yield to the summary: {labels:?}"
        );
        remove_rig(&rig);
    }

    /// Below the 60x6 minimum the ladder returns its smallest build —
    /// the newest turn, the separator and Close — for tmux to attempt
    /// with no draw guarantee. Drawability at and above the minimum is
    /// proven by the end-to-end minimum-geometry draw.
    #[test]
    fn board_below_minimum_returns_smallest_build_for_tmux_to_trim() {
        let rig = board_rig("floor", "s");
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:00:00Z",
            "floor words here",
        );
        let board = board_rows(&rig, "s");
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 4);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels.len(), 3, "{labels:?}");
        assert!(labels[0].contains("floor words here"), "{labels:?}");
        assert_eq!(labels[1], "", "the separator");
        assert_eq!(labels[2], "Close");
        remove_rig(&rig);
    }

    /// The viewer writes no turn text anywhere: the events file is byte-equal
    /// after the build and no file appears beside it.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test: snapshots its own scratch events file and dir listing"
    )]
    fn board_build_writes_no_turn_text() {
        let rig = board_rig("nowrite", "s");
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:00:00Z",
            "sealed turn words stay put",
        );
        let events_path = rig.dir.join("events.jsonl");
        std::fs::write(&events_path, "{\"ts\":\"x\"}\n").expect("events");
        let before = std::fs::read(&events_path).expect("snapshot");
        let mut names_before: Vec<_> = std::fs::read_dir(&rig.dir)
            .expect("list")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names_before.sort();
        let board = board_rows(&rig, "s");
        let _menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 60);
        assert!(
            board
                .turns
                .iter()
                .any(|turn| turn[2].contains("sealed turn words stay put")),
            "the fixture really renders, so the write check is not vacuous"
        );
        assert_eq!(std::fs::read(&events_path).expect("reread"), before);
        let mut names_after: Vec<_> = std::fs::read_dir(&rig.dir)
            .expect("list")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names_after.sort();
        assert_eq!(names_after, names_before);
        remove_rig(&rig);
    }

    /// Multibyte bodies keep alignment in cells: sanitized previews pad to
    /// the same separator column as ASCII ones.
    #[test]
    fn board_multibyte_bodies_keep_cells_aligned() {
        let rig = board_rig("cells", "s");
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:00:00Z",
            "plain ascii words",
        );
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:30:00Z",
            "grüße aus wien 日本",
        );
        let board = board_rows(&rig, "s");
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 200, 60);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        // Every turn's text starts at the same cell column, whatever the
        // body carried before sanitizing.
        let starts: Vec<usize> = labels[..2]
            .iter()
            .map(|label| {
                let mut parts = label.split(super::DIALOG_COLUMN_SEP);
                let head = format!(
                    "{}{}{}",
                    parts.next().expect("age"),
                    super::DIALOG_COLUMN_SEP,
                    parts.next().expect("seat")
                );
                crate::orchestrator::terminal_cells(&head)
            })
            .collect();
        assert_eq!(starts[0], starts[1], "{labels:?}");
        assert!(
            labels
                .iter()
                .any(|label| label.contains("gr??e aus wien ??")),
            "sanitized, never raw: {labels:?}"
        );
        remove_rig(&rig);
    }

    /// `show --board` parses to the Board view; any other step refuses it.
    #[test]
    fn show_parses_the_board_dialog_word() {
        let (step, captured) = parse(&show_argv(&["--board"])).expect("the board grammar");
        assert_eq!(step, Step::Show(super::ShowView::Board));
        assert_eq!(captured.session, "aedev");
        assert!(matches!(
            parse(&show_argv(&["--board", "--activity"])),
            Err(Refusal::Usage(_))
        ));
        assert!(matches!(
            parse(&argv("confirm", &["--board"])),
            Err(Refusal::Usage(_))
        ));
    }

    /// The root offers `Board…` on `b` between Memos and Flip; without a
    /// command the row stays out.
    #[test]
    fn the_root_offers_board_keyed_b() {
        let rows = vec![RootRow::Declaration("s (3m)".to_owned())];
        let (a, m, board_cmd, s) = (
            "run-shell -b 'a'",
            "run-shell -b 'm'",
            "run-shell -b 'b'",
            "run-shell -b 's'",
        );
        let menu = super::root_menu_full(
            "aedev",
            &["f".to_owned()],
            &rows,
            Some(a),
            Some(m),
            Some(board_cmd),
            stop_only(s),
        );
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "f",
                "",
                "s (3m)",
                "",
                "Activity…",
                "Memos…",
                "Board…",
                "",
                super::FLIP_ROW_LABEL,
                "",
                STOP_ROW_LABEL
            ]
        );
        let row = menu
            .items
            .iter()
            .find(|item| item.label == "Board…")
            .expect("Board row");
        assert_eq!(row.key, "b");
        assert!(matches!(&row.action, crate::tmux::MenuAction::Run(c) if c == board_cmd));
        let menu = super::root_menu_full(
            "aedev",
            &["f".to_owned()],
            &rows,
            Some(a),
            Some(m),
            None,
            stop_only(s),
        );
        assert!(
            menu.items.iter().all(|item| item.label != "Board…"),
            "no command, no row"
        );
    }

    /// A wide client gives every dialog its 160 text cells; a narrow one
    /// still clips harder and draws Close.
    #[test]
    fn wide_client_gives_all_three_dialogs_160_text_cells() {
        use crate::tmux::OptionReading;
        let now = board_now();
        let meta = parsed_meta(UUID_A, &["lead"]);
        let summary = "z".repeat(300);
        let container = event(
            "2026-09-17T08:00:00Z",
            "lead",
            "done",
            &format!(r#","summary":"{summary}"#),
        ) + "\n";
        let rows = super::activity_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&container),
            now,
        );
        let drawn = aligned(&rows, super::ACTIVITY_FIXED_CAPS, 296);
        let text = drawn[0].rsplit('·').next().expect("text column").trim();
        assert_eq!(crate::orchestrator::terminal_cells(text), 160, "{drawn:?}");
        let file = format!("2026-09-17T07:00:00Z\tcl:lead\tgoal\t{summary}\n");
        let rows = super::memo_cells(
            &OptionReading::Set(UUID_A.to_owned()),
            &meta,
            &events(&file),
            now,
        );
        let drawn = aligned(&rows, super::MEMO_FIXED_CAPS, 296);
        let text = drawn[0].rsplit('·').next().expect("text column").trim();
        assert_eq!(crate::orchestrator::terminal_cells(text), 160, "{drawn:?}");
        let rig = board_rig("wide", "s");
        plant_turn(
            &rig,
            BOARD_CURRENT,
            "2026-09-17T09:00:00Z",
            &"z".repeat(300),
        );
        let board = board_rows(&rig, "s");
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 296, 60);
        let label = menu.items[0].label.clone();
        let text = label.rsplit('·').next().expect("text column").trim();
        assert_eq!(crate::orchestrator::terminal_cells(text), 160, "{label:?}");
        let menu = super::select_board_dialog("Board", &board, super::BOARD_FIXED_CAPS, 40, 60);
        let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels.last(), Some(&"Close"), "{labels:?}");
        let text = labels[0].rsplit('·').next().expect("text column").trim();
        assert!(
            crate::orchestrator::terminal_cells(text) < 100,
            "narrow client clips harder: {labels:?}"
        );
        remove_rig(&rig);
    }

    /// No turns and no gaps is `board: none`, never an empty dialog.
    #[test]
    fn board_with_no_seats_reports_none() {
        use crate::tmux::OptionReading;
        let rig = board_rig("empty", "s");
        std::fs::write(
            rig.dir.join("meta"),
            format!("schema=2\nsession_id={UUID_A}\n"),
        )
        .expect("bare meta");
        let board = super::board_cells(
            "s",
            &rig.dir,
            None,
            &OptionReading::Set(UUID_A.to_owned()),
            &super::MetaSource::read(&rig.dir),
            board_now(),
        );
        assert!(board.turns.is_empty());
        assert_eq!(board.gaps, ["board: none".to_owned()]);
        assert!(board.summary.is_none());
        remove_rig(&rig);
    }
}
