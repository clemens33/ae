//! The orchestrator panel: a second chat column on the orchestrator, which is no row of the list. Its state, its keys
//! and its mouse live here; it is drawn and acted on through the chat column the main window uses.

use super::frames::Frames;
use super::handover::{self, OrchestratorView, PanelMode};
use super::{
    App, Arm, Armed, Buffer, Drawn, Instant, Key, Lane, Merged, Mouse, MouseKind, ORCH, Position,
    QUIT_WINDOW, Rc, Refusal, SeatRef, Timestamp, View, apply, draw, fleet, loader, model,
    overview, topics,
};

use super::model::{Side, Sides};
use crate::dictate::worker::{Finish, Note, Start, Worker};
use crate::dictate::{HoldOutcome, Progress, Refusal as Unkeyed, Settle};
use crate::transport::SidecarLost;

/// Whether this version starts a dictation from the panel mic: on, since ae
/// keeps a hold recording alive on its own control client and leaves the
/// text unsent in Claude (docs/app.md). Off, every click says
/// [`DICTATION_INACTIVE`] and sends no key.
const DICTATION_ACTIVE: bool = true;

/// The click's one line while [`DICTATION_ACTIVE`] is off. It names this
/// version, so it stays true for every launch, tool and pane state.
const DICTATION_INACTIVE: &str =
    "refused: ae dictation is not available in this version; no key was sent";

/// This version's own refusal, which wins over every other reason, or
/// `None` while [`DICTATION_ACTIVE`] is on.
const fn version_refusal() -> Option<&'static str> {
    if DICTATION_ACTIVE {
        None
    } else {
        Some(DICTATION_INACTIVE)
    }
}

/// A launch without ae's recorded hold-mode override (lead ruling).
const UNPROVED_LAUNCH: &str =
    "refused: this launch lacks ae's hold-mode dictation proof (docs/app.md)";

/// A dictation whose panel no longer shows its incarnation, said in the flash.
const LEFT: &str = "dictation: stopped; the panel no longer shows that orchestrator";

/// The second click's line: the stop has returned, so no Space follows it.
const STOPPING: &str = "dictation: stopping; no Space is sent after this";

/// The result ae could not tell apart from text it did not insert.
const UNVERIFIED: &str = "ae could not verify the result; check the orchestrator input";

/// The panel's line for a note the dictation sent while it ran.
const fn progress_line(progress: Progress) -> &'static str {
    match progress {
        Progress::Holding => "dictation: recording; click the mic again to stop",
        Progress::Transcribing => "dictation: transcribing",
    }
}

/// The panel's line for how a dictation ended; `None` for an owner that left.
/// Each says only what ae observed: an insert is left unsent, and nothing is
/// claimed about text ae did not see.
const fn finish_line(finish: Finish) -> Option<&'static str> {
    Some(match finish {
        Finish::Abandoned => return None,
        Finish::NotAttached(SidecarLost::Hooks(_)) => {
            "refused: dictation cannot attach safely with these tmux hooks (docs/app.md)"
        }
        Finish::NotAttached(_) => {
            "refused: dictation could not attach to the orchestrator; no key was sent"
        }
        Finish::Held { outcome, settled } => match (outcome, settled) {
            (HoldOutcome::Refused(Unkeyed::Stopped), _) => "dictation: stopped; no key was sent",
            (HoldOutcome::Refused(Unkeyed::Stalled), _) => {
                "refused: dictation read the orchestrator too slowly; no key was sent"
            }
            (HoldOutcome::Refused(Unkeyed::NotIdle), _) => {
                "refused: dictation did not start; no key was sent"
            }
            (HoldOutcome::Refused(Unkeyed::ManagedSettings), _) => crate::dictate::MANAGED,
            (HoldOutcome::Unstarted { visible: true, .. }, _) => {
                "Claude showed no hold warmup; two Spaces may stay in the orchestrator input"
            }
            (HoldOutcome::Unstarted { .. }, _) => {
                "refused: dictation did not start; check the orchestrator input"
            }
            (HoldOutcome::Lapsed { .. }, Some(Settle::Inserted)) => {
                "dictation: the text is in the orchestrator input, not sent"
            }
            (HoldOutcome::Lapsed { .. }, Some(Settle::Empty)) => {
                "dictation: no text is visible in the orchestrator input"
            }
            (HoldOutcome::Lapsed { .. }, Some(Settle::Unproved(_)) | None) => UNVERIFIED,
        },
    })
}

/// The running dictation: its worker, which reaps its control client when it
/// drops, and the notes it sends.
pub(super) struct Dictating {
    worker: Worker,
    notes: std::sync::mpsc::Receiver<Note>,
    /// The incarnation it started on: its notes go to no other.
    pin: String,
}

/// The open orchestrator panel: how it stands, what it is bound to, and its
/// own chat column.
pub(super) struct Panel {
    /// The panel's own zoom: it holds the keys and fills the whole frame, the
    /// sidebar not drawn. It ends with the panel.
    pub(super) full: bool,
    /// It takes the keys; the main column does otherwise.
    focused: bool,
    /// The incarnation it acts on, or why it acts on none.
    bind: Bind,
    /// When it opened: a press made on a panel drawn before is not this one's.
    since: Instant,
    pub(super) column: Column,
}

impl Panel {
    /// The incarnation the panel is bound to; `None` while it acts on none.
    pub(super) fn pin(&self) -> Option<&str> {
        match &self.bind {
            Bind::Live(uuid) => Some(uuid),
            Bind::Awaiting { .. } | Bind::Line(_) => None,
        }
    }

    pub(super) fn handover(&self) -> Option<OrchestratorView> {
        let mode = match (self.full, self.focused) {
            (true, _) => PanelMode::Full,
            (false, true) => PanelMode::Side,
            (false, false) => PanelMode::SideMain,
        };
        Some(OrchestratorView {
            id: self.pin()?.to_owned(),
            mode,
            pages: self.column.chat.pages,
            rows: self.column.chat.rows,
        })
    }
}

/// What the open panel acts on. The cause of its opening decides whether a
/// later proof may bind it: only an opening that asked for the seat waits.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Bind {
    /// The incarnation it opened on or waited for: it never takes another.
    Live(String),
    /// It opened with no orchestrator running and asked for the seat under
    /// `generation`: the first proof of the seat binds it. `line` is what the
    /// ask said last, `None` before it answered or when it ran.
    Awaiting {
        line: Option<String>,
        generation: u64,
    },
    /// It acts on nothing until it is opened again, and says why.
    Line(String),
}

/// What an awaiting panel says before its ask tells more.
const AWAITING: &str = "waiting for the orchestrator seat";

/// What a bound panel says once its seat no longer runs.
const LOST: &str = "orchestrator stopped; O starts it";

/// The state a chat column draws and acts from, beyond the model's chat:
/// the main column's lives in the [`App`], the panel's here, and
/// [`App::swap_column`] trades them.
#[derive(Default)]
pub(super) struct Column {
    chat: model::Chat,
    lane: Rc<Lane>,
    merged: Option<Merged>,
    loading: bool,
    restored: bool,
    overview: overview::Overview,
    pair: Vec<String>,
    read_only: String,
    read_line: String,
    draft_view: View,
    draft: String,
    keyed: Option<(Rc<Lane>, Rc<[u64]>)>,
    pub(super) layout: draw::Layout,
    pub(super) frames: Frames,
    drawn: Option<Drawn>,
}

/// What a panel frame draws of its chat's turns, one entry per turn.
struct PanelTurns {
    keys: Rc<[u64]>,
    folds: Vec<u64>,
    open: Vec<bool>,
    sent: Vec<bool>,
    /// The cut to the topic the chat stands under.
    only: Option<topics::Sifted>,
}

/// The orchestrator's state beside the main column.
#[derive(Default)]
pub(super) struct Orch {
    /// Whether the last fleet read proved one orchestrator incarnation.
    pub(super) proof: loader::Proof,
    /// Whether any proof has answered: before one, `proof` says nothing.
    answered: bool,
    /// The keyboard cursor stands on the sidebar's orchestrator entry.
    pub(super) on_entry: bool,
    /// The recorded role can also sit under a noncanonical name.
    pub(super) holder: Option<String>,
    /// The running role incarnation a composer may offer for a redirect.
    pub(super) route: Option<super::RoleRoute>,
    /// The open panel; `None` while it is hidden.
    pub(super) panel: Option<Panel>,
    /// The panel's column stands in the app's fields now ([`App::in_panel`]).
    pub(super) active: bool,
    /// The panel the reader was last told of.
    pub(super) told: Option<String>,
    /// What the next proof opens.
    pub(super) opening: Opening,
    /// The generation of the last seat ask an opening made.
    asked: u64,
    /// When the panel raised the hint row's flash: its own line, which
    /// hiding the panel drops.
    flash: Option<Instant>,
    /// The newest voice read of the seat's pane, with the incarnation it read.
    pub(super) voice: Option<(String, draw::Mic)>,
    /// The full panel's topic list: its fold, its scroll and its newest read.
    /// It outlives the panel, so its fold lasts for the run.
    pub(super) topics: topics::Shelf,
}

impl Orch {
    /// An app homed on the orchestrator shows it in its panel, full.
    pub(super) fn homed(home: Option<&str>) -> Self {
        let opening = if home == Some(ORCH) {
            Opening::Home
        } else {
            Opening::No
        };
        Self {
            opening,
            ..Self::default()
        }
    }
}

/// What the next proof of the orchestrator opens.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) enum Opening {
    #[default]
    No,
    /// The app's home is the orchestrator.
    Home,
    /// A handed-over view of the orchestrator, bound to this uuid.
    Handed(String),
    /// A carried panel, its timestamp, and whether the app is homed here.
    Restore(OrchestratorView, i64, bool),
    /// The panel as the durable file left it, `None` for one left closed, and
    /// whether the app is homed here. Judged by the first proof alone, with no
    /// age: only a proven seat opens it, whatever incarnation, and a panel left
    /// closed stays closed even for a homed app.
    Saved(Option<OrchestratorView>, bool),
}

/// The pane target a panel frame drew, as the frozen frame the seat keys act
/// on: the orchestrator session, the incarnation and its one main seat.
fn pane_drawn((uuid, seat): (String, Option<SeatRef>)) -> Drawn {
    Drawn {
        session: ORCH.to_owned(),
        uuid,
        focused: seat.as_ref().map(|seat| seat.name.clone()),
        rows: seat
            .map(|seat| (seat.name.clone(), Some(seat)))
            .into_iter()
            .collect(),
    }
}

/// Why a running orchestrator is no incarnation the panel can bind.
fn unproven(gap: &str) -> String {
    format!("orchestrator unproven: {gap}")
}

/// `line` as the sidebar's entry shows it: the first word in it that is the
/// session's name is [`draw::ORCH_LABEL`] there. A word that already stands
/// under the label (`ae orchestrator: no profile …`) is left as it is. `None`
/// when no word of the line is the name: it inside `orchestrator.config` or
/// `orchestrators` is no mention of the session.
fn labelled(line: &str) -> Option<String> {
    // A word is part of a longer name when a letter, digit, `_`, `-` or `/`
    // touches it, or a `.` that a letter or digit follows (`orchestrator.config`).
    let joins = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '.');
    let glued_after = |after: &str| {
        let mut chars = after.chars();
        match chars.next() {
            Some('.') => chars.next().is_some_and(char::is_alphanumeric),
            Some(c) => joins(c),
            None => false,
        }
    };
    let at = line.match_indices(ORCH).map(|(at, _)| at).find(|&at| {
        let (before, after) = (&line[..at], &line[at + ORCH.len()..]);
        !before.ends_with(joins) && !glued_after(after)
    })?;
    let under = line[..at + ORCH.len()]
        .strip_suffix(draw::ORCH_LABEL)
        .is_some_and(|rest| !rest.ends_with(joins));
    Some(if under {
        line.to_owned()
    } else {
        format!(
            "{}{}{}",
            &line[..at],
            draw::ORCH_LABEL,
            &line[at + ORCH.len()..]
        )
    })
}

/// What the open panel's view state does with a browse byte (see
/// [`App::panel_byte`]).
pub(super) enum PanelByte {
    /// The main column takes it, as with no panel.
    Main,
    /// The main column takes it, as with no panel, after a full panel turned
    /// side so the selection shows.
    Select,
    /// The panel's own column takes it.
    Panel,
    /// It does nothing in the panel.
    Inert,
    /// `o`: the panel's own pane key ([`App::pane_key`]).
    Open,
}

impl App {
    /// The mouse over a panel in the chat column, the seat view or the reader.
    pub(super) fn panel_mouse(&mut self, mouse: Mouse, fresh: bool, reading: bool) -> bool {
        match mouse.kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let up = mouse.kind == MouseKind::WheelUp;
                if self.layout.in_list(mouse) {
                    let start = self.layout.list_start.unwrap_or(0);
                    self.model.wheel_list(up, start, self.layout.list_max)
                } else if self.layout.in_body(mouse) {
                    self.model.wheel_body(up, self.layout.body_max)
                } else if self.layout.in_chat_body(mouse) {
                    if reading {
                        self.model.reader_wheel(up);
                    } else {
                        self.model.peek_wheel(up);
                    }
                    true
                } else {
                    false
                }
            }
            MouseKind::Click => match self.layout.hit(mouse) {
                Some(draw::Hit::Session(name)) if self.model.selected() == Some(name.as_str()) => {
                    if reading {
                        self.close_reader();
                    } else {
                        self.close_peek();
                    }
                    true
                }
                Some(
                    draw::Hit::Session(_)
                    | draw::Hit::Seat(_)
                    | draw::Hit::Stopped
                    | draw::Hit::Spawned
                    | draw::Hit::Zoom,
                ) => self.clicked(mouse, fresh),
                _ if self.layout.grab(mouse).is_some() => self.clicked(mouse, fresh),
                _ => {
                    self.arm(mouse, None, fresh);
                    false
                }
            },
            MouseKind::Drag => self.drag(mouse) || self.stretch(mouse),
            MouseKind::Release => {
                let ended = self.model.let_go();
                self.finish(mouse) || ended
            }
            MouseKind::Menu => false,
        }
    }

    /// [`App::mouse_made`] for a press on the open panel, `None` for any
    /// other: the panel frame on screen when it was made stands in for the
    /// panel's current one, from the panel column's own history, while the
    /// main column's frames resolve the rest as for any press; one made on a
    /// panel frame the bound dropped is not taken. The panel's cells are the
    /// ones the press's own frame drew, whatever mode the panel took since; a
    /// press on a panel that closed or opened again since is not taken.
    pub(super) fn panel_made(&mut self, mouse: Mouse, origin: Instant) -> Option<bool> {
        if mouse.kind != MouseKind::Click || self.orch.active {
            return None;
        }
        let at = Position::new(mouse.column, mouse.row);
        (self.layout_at(origin).panel).filter(|cells| cells.contains(at))?;
        let Some(panel) = self
            .orch
            .panel
            .as_mut()
            .filter(|panel| panel.since <= origin)
        else {
            return Some(self.frame_gone());
        };
        if panel.column.frames.gone(origin) {
            return Some(self.frame_gone());
        }
        let seen = panel.column.frames.seen(origin)?;
        let older = panel.column.frames.take(seen);
        let current = std::mem::replace(&mut panel.column.layout, older);
        let fresh = panel.column.layout.same_text(&current, at);
        let acted = self.frame_made(mouse, origin, Some(fresh));
        if let Some(panel) = self.orch.panel.as_mut() {
            let older = std::mem::replace(&mut panel.column.layout, current);
            panel.column.frames.put(seen, older);
        }
        Some(acted)
    }
}

/// How a copy names its text: `1 line`, `3 lines`.
/// The orchestrator panel: a second chat column on the orchestrator, which is
/// no row of the list. Its column state lives in [`Panel::column`] and stands
/// in the app's own fields only inside [`App::in_panel`], so the chat's
/// renderer, keys and composer serve it unchanged.
impl App {
    /// Trade the main column's state for the panel's, either way.
    fn swap_column(&mut self) {
        let Some(panel) = self.orch.panel.as_mut() else {
            return;
        };
        let column = &mut panel.column;
        self.model.swap_chat(&mut column.chat);
        std::mem::swap(&mut self.lane, &mut column.lane);
        std::mem::swap(&mut self.merged, &mut column.merged);
        std::mem::swap(&mut self.loading, &mut column.loading);
        std::mem::swap(&mut self.restored, &mut column.restored);
        std::mem::swap(&mut self.overview, &mut column.overview);
        std::mem::swap(&mut self.pair, &mut column.pair);
        std::mem::swap(&mut self.read_only, &mut column.read_only);
        std::mem::swap(&mut self.read_line, &mut column.read_line);
        std::mem::swap(&mut self.draft_view, &mut column.draft_view);
        std::mem::swap(&mut self.draft, &mut column.draft);
        std::mem::swap(&mut self.keyed, &mut column.keyed);
        std::mem::swap(&mut self.layout, &mut column.layout);
        std::mem::swap(&mut self.frames, &mut column.frames);
        std::mem::swap(&mut self.drawn, &mut column.drawn);
        self.orch.active = !self.orch.active;
    }

    /// Run `act` with the panel's column in the app's fields, then put the
    /// main column back and tell the reader what changed. `None` with no
    /// panel open.
    pub(super) fn in_panel<R>(&mut self, act: impl FnOnce(&mut Self) -> R) -> Option<R> {
        self.orch.panel.as_ref()?;
        if self.orch.active {
            return Some(act(self));
        }
        let flash = |app: &Self| app.flash.as_ref().map(|(_, at)| *at);
        let before = flash(self);
        self.swap_column();
        let done = act(self);
        if self.orch.active {
            self.swap_column();
        }
        if flash(self) != before && self.orch.panel.is_some() {
            self.orch.flash = flash(self);
        }
        self.focus();
        Some(done)
    }

    /// Whether the open panel takes the keys.
    pub(super) fn panel_focused(&self) -> bool {
        self.orch.panel.as_ref().is_some_and(|panel| panel.focused)
    }

    /// The session the running entry writes.
    pub(super) fn writer_name(&self) -> Option<&str> {
        self.writer.as_ref().map(|writer| writer.console.name())
    }

    /// Whether the input `key` is the panel's own: the seat incarnation the
    /// open panel is pinned to. A listed session of the seat's name is an
    /// ordinary session, whatever its name.
    pub(super) fn panel_entry(&self, key: &(String, String)) -> bool {
        key.0 == ORCH && self.orch.panel.as_ref().and_then(Panel::pin) == Some(key.1.as_str())
    }

    /// Whether the running entry is the panel's own ([`App::panel_entry`]).
    fn writes_panel(&self) -> bool {
        (self.writer.as_ref()).is_some_and(|writer| self.panel_entry(&writer.key()))
    }

    /// Whether the column standing in the app's fields writes: the entry is
    /// its own, not the other column's.
    pub(super) fn writes_here(&self) -> bool {
        self.composing()
            && self
                .writer_name()
                .is_none_or(|name| Some(name) == self.model.selected())
    }

    /// Why the open panel acts on nothing now; `None` while the orchestrator
    /// is the incarnation it is bound to. It never takes another. A fleet read
    /// that shows the seat stopped is a loss already: the loader sends that
    /// read and its proof as two wakes, and a frame between them never draws
    /// the stopped seat.
    pub(super) fn panel_line(&self) -> Option<String> {
        let panel = self.orch.panel.as_ref()?;
        let pin = match &panel.bind {
            Bind::Live(pin) => pin,
            Bind::Awaiting { line, .. } => {
                return Some(line.clone().unwrap_or_else(|| AWAITING.to_owned()));
            }
            Bind::Line(line) => return Some(line.clone()),
        };
        let stopped =
            (self.entry(ORCH)).is_some_and(|seat| seat.status == crate::digest::Status::Stopped);
        match &self.orch.proof {
            loader::Proof::Proven(uuid) if uuid == pin && stopped => Some(LOST.to_owned()),
            loader::Proof::Proven(uuid) if uuid == pin => None,
            loader::Proof::Proven(_) => Some("orchestrator replaced; O reopens".to_owned()),
            loader::Proof::Gap(gap) => Some(unproven(gap)),
            loader::Proof::Absent => Some(LOST.to_owned()),
        }
    }

    /// End the panel's entry once the panel acts on nothing: no HELD reason,
    /// and its draft stays under its input. The fleet read that stops the
    /// seat ([`App::absorb`]) and the proof after it ([`App::proved`]) both
    /// call it, so no frame between the two keeps a writable composer.
    pub(super) fn end_inert_panel_entry(&mut self) {
        if self.panel_line().is_some() && self.writes_panel() {
            self.write(false);
        }
    }

    /// What the seat ask of `generation` came to: an awaiting panel of that
    /// generation shows its line, and a refusal ends the wait. Anything else
    /// is an older opening's and changes nothing.
    pub(super) fn seated(&mut self, generation: u64, said: loader::Said) {
        let Some(panel) = self.orch.panel.as_mut() else {
            return;
        };
        let Bind::Awaiting {
            generation: asked, ..
        } = panel.bind
        else {
            return;
        };
        if asked != generation {
            return;
        }
        panel.bind = match said {
            loader::Said::Waiting(line) => Bind::Awaiting { line, generation },
            loader::Said::Refused(line) => Bind::Line(line),
        };
        self.in_panel(Self::show);
    }

    /// Count seats on the same ring that the jump key visits. An open
    /// panel can still be proving its seat, so include only a proven holder.
    pub(super) fn needy_agents(&self) -> draw::Attention {
        let count = |name: &str| {
            self.needs.get(name).map_or(0, |section| {
                section
                    .rows
                    .iter()
                    .filter(|row| matches!(row.verdict, crate::console::needs::Verdict::Reason(_)))
                    .count()
            })
        };
        let shown = if self.model.columns().drawing_panel {
            Some(ORCH)
        } else {
            self.model.selected()
        };
        let mut sign = draw::Attention {
            count: 0,
            here: true,
        };
        let mut include = |name: &str| {
            let agents = count(name);
            sign.count += agents;
            sign.here &= agents == 0 || shown == Some(name);
        };
        for row in self.fleet.rows.iter().filter(|row| row.needy) {
            include(&row.name);
        }
        if self.orchestrator_needy() {
            include(ORCH);
        }
        sign
    }

    /// Whether the orchestrator needs the human as a target of `!` and the
    /// button: the incarnation the open panel is pinned to, or while hidden
    /// the one this read proved.
    fn orchestrator_needy(&self) -> bool {
        let proven = match &self.orch.panel {
            Some(_) => self.panel_line().is_none(),
            None => matches!(self.orch.proof, loader::Proof::Proven(_)),
        };
        // A proof proves the role holder named `orchestrator`.
        proven
            && fleet::orchestrator(
                &self.world,
                Some(ORCH),
                &self.facts,
                &self.needs,
                Timestamp::now(),
            )
            .is_some_and(|row| row.needy)
    }

    /// How the panel stands, for the model to draw by.
    pub(super) fn columns(&self) -> model::Columns {
        model::Columns {
            needy: self.orchestrator_needy(),
            ..self.stand_columns()
        }
    }

    /// [`App::columns`] without the needs-you mark: what the geometry reads,
    /// from the logical state (the zoom bits), never from the last frame.
    pub(super) fn stand_columns(&self) -> model::Columns {
        model::Columns {
            panel: self
                .orch
                .panel
                .as_ref()
                .map(|panel| (panel.full, panel.focused)),
            zoom: self.model.zoom(),
            topics: self.topic_sides(),
            ..model::Columns::default()
        }
    }

    /// Open the panel with the keys, side by side or `full`, on the
    /// incarnation this read proved: one step, so what it shows and what it
    /// pinned cannot differ. With no orchestrator running it asks the reader
    /// for the seat and waits for its proof; an unproven one opens it inert.
    pub(super) fn open_panel(&mut self, full: bool) {
        if self.orch.panel.is_some() {
            return;
        }
        if self.composing() || self.held.is_some() {
            self.write(false);
        }
        let bind = match &self.orch.proof {
            loader::Proof::Proven(uuid) => Bind::Live(uuid.clone()),
            loader::Proof::Gap(gap) => Bind::Line(unproven(gap)),
            loader::Proof::Absent => {
                self.orch.asked += 1;
                let generation = self.orch.asked;
                if let Some(ask) = &self.ask {
                    let _ = ask.send(loader::Request::Seat(generation));
                }
                Bind::Awaiting {
                    line: None,
                    generation,
                }
            }
        };
        self.orch.panel = Some(Panel {
            full,
            focused: true,
            bind,
            since: Instant::now(),
            column: Column {
                chat: model::Chat::of(ORCH),
                ..Column::default()
            },
        });
        // `show` sets the column's `loading` on every path.
        self.in_panel(Self::show);
    }

    /// Hide the panel: its entry ends, its draft stays under its input.
    pub(super) fn close_panel(&mut self) {
        if self.orch.active {
            self.swap_column();
        }
        // No entry is HELD here: every caller acts on a press, which ended
        // it, or on a key, which a HELD entry takes for itself.
        if self.writes_panel() {
            self.write(false);
        }
        self.orch.panel = None;
        // A panel opened again gives its keys to its chat first.
        self.orch.topics.focus = None;
        let mine = std::mem::take(&mut self.orch.flash);
        self.flash
            .take_if(|(_, at)| mine.is_some_and(|mine| mine == *at));
        self.focus();
    }

    /// `O` and the button: open the panel beside the main column, or hide
    /// it; an open panel a main column covers takes the keys and shows.
    pub(super) fn toggle_panel(&mut self) {
        match self.panel_area() {
            _ if self.orch.panel.is_none() => self.open_panel(self.model.zoom()),
            None => self.bring_panel(),
            Some(_) => self.close_panel(),
        }
    }

    /// The panel takes the keys. It comes up zoomed while the main column is
    /// zoomed, so the frame keeps its look as the keys move: leaving the zoom
    /// is `X` or `F`, never a side effect of the keys.
    fn bring_panel(&mut self) {
        self.focus_column(true);
        if self.model.zoom() {
            self.set_full(true);
        }
    }

    /// Set the open panel's own zoom. A change ends a selection, as the
    /// frame's own change does a frame later: the key that made it must not
    /// leave one running against the cells it replaced.
    fn set_full(&mut self, full: bool) {
        if let Some(panel) = self.orch.panel.as_mut()
            && std::mem::replace(&mut panel.full, full) != full
        {
            self.model.reshaped();
        }
    }

    /// The steer-off line of the lane shown for session `name`, of incarnation
    /// `pin` when the column is bound to one.
    fn steer_of(&self, name: &str, pin: Option<&str>) -> Option<&str> {
        let shown = self.shown.get(name)?;
        let bound = pin.is_none_or(|pin| shown.id == pin);
        shown.steer.as_deref().filter(|_| bound)
    }

    /// The line the open panel draws in a frame of `area`: its pinned seat's,
    /// while the panel is drawn there and bound to a running seat.
    fn panel_steer(&self, area: ratatui_core::layout::Rect) -> Option<&str> {
        let pin = self.orch.panel.as_ref()?.pin()?;
        draw::panel_area(area, self.model.split(), self.stand_columns())?;
        if self.panel_line().is_some() {
            return None;
        }
        self.steer_of(ORCH, Some(pin))
    }

    /// The rows above the composer of `name`, the selection: the steer-off
    /// line, unless the panel draws it, then the kept lines that wait.
    pub(super) fn column_steer(
        &self,
        name: &str,
        area: ratatui_core::layout::Rect,
    ) -> Option<String> {
        let panel_draws = name == ORCH && self.panel_steer(area).is_some();
        let steer = self.steer_of(name, None).filter(|_| !panel_draws);
        let input = self.shown_input();
        let behind = input.is_some_and(crate::console::input::Input::offering);
        let typing = !behind && input.is_some_and(|input| !input.draft().is_empty());
        let count = self.waiting.get(name).filter(|_| !typing);
        let waiting = count.and_then(|&(_, n)| crate::console::input::waiting_words(n, behind));
        let lines: Vec<&str> = steer.into_iter().chain(waiting.as_deref()).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// The cells the open panel covers in the last frame, `None` while it is
    /// closed or the main column covers it.
    pub(super) fn panel_area(&self) -> Option<ratatui_core::layout::Rect> {
        self.orch.panel.as_ref()?;
        draw::panel_area(self.layout.area(), self.model.split(), self.stand_columns())
    }

    /// `F` and the panel's mode label: the panel's own zoom, on or off. Turning
    /// it on takes the keys and fills the whole frame, a resize-forced full
    /// column too (that one is a fallback of the layout, never the human's
    /// zoom). Turning it off shows the side panel and leaves the main column's
    /// own zoom stored: it shows again when the main column holds the keys,
    /// as when the panel closes. Whether the panel is open.
    pub(super) fn flip_panel(&mut self) -> bool {
        let Some(full) = self.orch.panel.as_ref().map(|panel| panel.full) else {
            return false;
        };
        if !full {
            self.focus_column(true);
        }
        self.set_full(!full);
        true
    }

    /// `X` and the main column's zoom label: the zoom of the column that holds
    /// the keys, on or off. The panel's own zoom is [`App::flip_panel`], which
    /// this is while the panel holds the keys.
    pub(super) fn flip_zoom(&mut self) -> bool {
        if self.panel_focused() {
            return self.flip_panel();
        }
        self.model.set_zoom(!self.model.zoom());
        true
    }

    /// A click on the main column header's zoom label: the label names the
    /// action (`X zoom` on a split frame, `X unzoom` on a zoomed one), so the
    /// click sets the opposite of what the frame drew. The press already gave
    /// the main column the keys; its stored zoom may differ from that frame.
    pub(super) fn click_zoom(&mut self) -> bool {
        let zoom = !self.model.columns().zoomed();
        self.model.set_zoom(zoom);
        true
    }

    /// Give the keys to the panel or to the main column: a change ends the
    /// running entry as Esc does, its draft kept under its own input. A full
    /// panel keeps them: the main column it covers never holds the keys, so
    /// it never writes unseen.
    pub(super) fn focus_column(&mut self, on_panel: bool) {
        let Some(panel) = self.orch.panel.as_mut() else {
            return;
        };
        if panel.focused == on_panel || (panel.full && !on_panel) {
            return;
        }
        panel.focused = on_panel;
        if self.composing() || self.held.is_some() {
            self.write(false);
        }
    }

    /// What the sidebar's orchestrator entry says: the fullest words first,
    /// then what a narrower row says. Why no orchestrator runs is said in the
    /// words the panel says it in. Wherever those words name the session, the
    /// entry shows [`draw::ORCH_LABEL`] in its place.
    pub(super) fn entry_says(&self) -> (String, String) {
        let name = || draw::ORCH_LABEL.to_owned();
        let line = match (&self.orch.panel, &self.orch.proof) {
            _ if !self.orch.answered => None,
            (Some(_), _) => self.panel_line(),
            (None, loader::Proof::Proven(_)) => None,
            (None, loader::Proof::Gap(gap)) => Some(unproven(gap)),
            (None, loader::Proof::Absent) => Some(LOST.to_owned()),
        };
        match line {
            None => (name(), name()),
            Some(line) if line == LOST => (
                labelled(&line).unwrap_or(line),
                format!("{}  O starts it", name()),
            ),
            Some(line) => match labelled(&line) {
                Some(says) => (says, name()),
                None => (format!("{}  {line}", name()), name()),
            },
        }
    }

    /// Whether the keyboard cursor stands on an entry that is on screen: a
    /// frame with no sidebar, or one a full panel covers, has none.
    pub(super) fn entry_cursor(&self) -> bool {
        self.orch.on_entry && self.entry_shown()
    }

    /// Whether the last frame drew the entry and nothing of the panel over it.
    fn entry_shown(&self) -> bool {
        (self.layout.entry)
            .is_some_and(|entry| (self.layout.panel).is_none_or(|panel| !panel.intersects(entry)))
    }

    /// A list step against the entry: `Up` from the first row, or with no row,
    /// goes onto it, and `Down` from it goes back to the first row. Whether the
    /// entry took the key.
    pub(super) fn entry_step(&mut self, key: model::Key, origin: Instant) -> bool {
        let on = self.entry_cursor();
        match key {
            model::Key::Up if on => true,
            model::Key::Up
                if self.entry_shown()
                    && self.model.position(&self.fleet).is_none_or(|at| at == 0) =>
            {
                self.orch.on_entry = true;
                true
            }
            model::Key::Down if on => {
                self.orch.on_entry = false;
                if !self.fleet.rows.is_empty() {
                    let act = self.model.select_at(&self.fleet, 0);
                    let _ = apply(self, &act, origin);
                }
                true
            }
            _ => false,
        }
    }

    /// `!`: the next entry that needs the human after the cursor, in one ring
    /// of the orchestrator first and then the rows, wrapping. The cursor is
    /// the orchestrator while the panel holds the keys, else the selection.
    /// The orchestrator opens or focuses the side panel; a row is selected in
    /// the main column, which takes the keys, a full panel turning side.
    pub(super) fn next_need(&mut self) -> bool {
        self.orch.on_entry = false;
        let count = self.fleet.rows.len() + 1;
        let cursor = if self.panel_focused() {
            Some(0)
        } else {
            self.model.position(&self.fleet).map(|at| at + 1)
        };
        let after = cursor.map_or(0, |at| at + 1);
        let orchestrator = self.orchestrator_needy();
        let target =
            (0..count)
                .map(|step| (after + step) % count)
                .find(|at| match at.checked_sub(1) {
                    None => orchestrator,
                    Some(row) => self.fleet.rows[row].needy,
                });
        match target {
            None => false,
            Some(0) => {
                // The orchestrator comes up the way the main column stands: beside
                // it, or zoomed with it.
                if self.orch.panel.is_none() {
                    self.open_panel(self.model.zoom());
                }
                self.focus_column(true);
                self.set_full(self.model.zoom());
                true
            }
            Some(at) => {
                self.set_full(false);
                self.focus_column(false);
                let act = self.model.select_at(&self.fleet, at - 1);
                let _ = apply(self, &act, Instant::now());
                true
            }
        }
    }

    /// Who takes browse byte `byte` while the panel holds the keys: the
    /// list's own keys stay the main column's beside a side panel and turn a
    /// full one side to show what they select, `v` (the seat view) does
    /// nothing, `o` is the panel's pane key, and the rest is the panel's chat.
    pub(super) fn panel_byte(&self, byte: u8) -> PanelByte {
        let full = self.orch.panel.is_some()
            && draw::panel_full(self.layout.area(), self.model.split(), self.stand_columns());
        match byte {
            b'v' => PanelByte::Inert,
            b'o' => PanelByte::Open,
            b'1'..=b'9' | b'j' | b'k' if full => PanelByte::Select,
            b'1'..=b'9' | b'j' | b'k' | b'q' | b',' | b'?' | b's' | b'z' | b'Z' | b'm' => {
                PanelByte::Main
            }
            _ => PanelByte::Panel,
        }
    }

    /// What the panel's pane target opens: the incarnation the panel is bound
    /// to and, when the roster read of that same incarnation holds one, its
    /// main seat. `None` while the panel is bound to none.
    fn pane_target(&self) -> Option<(String, Option<SeatRef>)> {
        let pin = self.orch.panel.as_ref().and_then(Panel::pin)?;
        let seat = (self.shown.get(ORCH))
            .filter(|shown| shown.id == pin)
            .and_then(|shown| shown.roster.as_deref())
            .and_then(|roster| (roster.iter()).find(|seat| seat.slot == crate::watchdog::MAIN_SLOT))
            .cloned();
        Some((pin.to_owned(), seat))
    }

    /// `o` while the panel holds the keys: the first press arms on the pane
    /// target the last panel frame drew and moves nothing, the second within
    /// the window opens THAT target, whatever the panel drew since. A panel
    /// bound to no running orchestrator refuses at once and arms nothing,
    /// and so does a second press that finds it so ([`App::pane_refusal`]):
    /// the key never starts or resumes the seat. Whether the frame is due.
    pub(super) fn pane_key(&mut self, origin: Instant) -> bool {
        self.in_panel(|app| app.pane_press(origin)).is_some()
    }

    /// [`App::pane_key`] with the panel's column in the app's fields.
    fn pane_press(&mut self, origin: Instant) {
        let armed = (self.armed.take())
            .filter(|armed| origin.saturating_duration_since(armed.at) <= QUIT_WINDOW);
        if let Some(Armed {
            what: Arm::Pane(drawn),
            ..
        }) = armed
        {
            return self.pane_open(&drawn);
        }
        if let Some(why) = self.pane_refusal() {
            return self.pane_said(why.line(ORCH));
        }
        let drawn = pane_drawn(self.layout.pane.clone().unwrap_or_default());
        match drawn.seat() {
            Ok(_) => {
                self.armed = Some(Armed {
                    at: origin,
                    what: Arm::Pane(drawn),
                });
            }
            Err(why) => self.pane_said(why.line(ORCH)),
        }
    }

    /// A press on the panel header's `pane` word: it opens at once what the
    /// frame that drew the word read, as the second `o` does.
    pub(super) fn pane_click(&mut self) -> bool {
        let target = (self.orch.panel.as_ref()).and_then(|panel| panel.column.layout.pane.clone());
        let drawn = pane_drawn(target.unwrap_or_default());
        self.in_panel(|app| app.pane_open(&drawn)).is_some()
    }

    /// The panel header's mic. While a dictation runs, a click stops it: no
    /// Space is written once the stop returns. Otherwise the same incarnation
    /// and seat proof the `pane` word makes, then the refusal chain, then one
    /// dictation on its own control client.
    pub(super) fn mic_click(&mut self) -> bool {
        let target = (self.orch.panel.as_ref()).and_then(|panel| panel.column.layout.pane.clone());
        let drawn = pane_drawn(target.unwrap_or_default());
        self.in_panel(|app| {
            if let Some(run) = &app.dictating {
                run.worker.stop();
                app.pane_said(STOPPING.to_owned());
                return;
            }
            let label = drawn.focused.as_deref().unwrap_or(ORCH).to_owned();
            match app.mic_start(&drawn, &label) {
                Ok(start) => app.dictate(&drawn.uuid, start),
                Err(line) => app.pane_said(line),
            }
        })
        .is_some()
    }

    /// Start one dictation `start` on the incarnation `pin`: its notes land
    /// in [`App::dictation_heard`].
    fn dictate(&mut self, pin: &str, start: Start) {
        let (tell, notes) = std::sync::mpsc::channel();
        let started = Worker::start(start, move |note| {
            let _ = tell.send(note);
        });
        match started {
            Ok(worker) => {
                self.dictating = Some(Dictating {
                    worker,
                    notes,
                    pin: pin.to_owned(),
                });
            }
            Err(why) => self.pane_said(format!(
                "refused: dictation could not start its worker ({why}); no key was sent"
            )),
        }
    }

    /// Whether the panel still shows the incarnation `pin` a dictation runs
    /// on. A closed or rebound panel, or a replaced, absent or stopped
    /// orchestrator is a loss. A gap in the proof is not, because each read
    /// and each Space of the worker proves the pane, its session and its
    /// process again.
    fn dictation_kept(&self, pin: &str) -> bool {
        if self.orch.panel.as_ref().and_then(Panel::pin) != Some(pin) {
            return false;
        }
        self.panel_line().is_none() || matches!(self.orch.proof, loader::Proof::Gap(_))
    }

    /// The notes the running dictation sent since the last frame, each said
    /// in the panel; the last one ends it. A panel that no longer shows the
    /// running incarnation, or that closed, ends it first (`dictation_kept`): the worker stops,
    /// skips its settle and reaps its client, and none of its notes reaches
    /// another panel. Whether anything changed.
    pub(super) fn dictation_heard(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;

        let Some(run) = &self.dictating else {
            return false;
        };
        if !self.dictation_kept(&run.pin) {
            self.dictating = None;
            self.flash = Some((LEFT.to_owned(), Instant::now()));
            return true;
        }
        let mut lines = Vec::new();
        let finished = loop {
            match run.notes.try_recv() {
                Ok(Note::Progress(progress)) => lines.push(progress_line(progress).to_owned()),
                Ok(Note::Finished(finish)) => {
                    lines.extend(finish_line(finish).map(ToOwned::to_owned));
                    break true;
                }
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => {
                    lines.push(UNVERIFIED.to_owned());
                    break true;
                }
            }
        };
        if finished {
            self.dictating = None;
        }
        let heard = finished || !lines.is_empty();
        self.in_panel(|app| {
            for line in lines {
                app.pane_said(line);
            }
        });
        heard
    }

    /// Why the mic starts no dictation now, or the server and the proved
    /// pane it starts on. While [`DICTATION_ACTIVE`] is off, this version's
    /// own refusal wins over every other reason, so no line promises that a
    /// relaunch or an idle Claude would help. Once on, each gate in its
    /// order: the bound incarnation and its proven pane, the tool, this
    /// launch's hold-mode proof, then one fresh capture: no dictation running,
    /// an empty composer, an idle Claude, a footer it reads. Last, the pane's
    /// process, which every key of the dictation is checked against.
    fn mic_start(&self, drawn: &Drawn, label: &str) -> Result<Start, String> {
        use crate::harness_state::{Dictation, HarnessState, dictation, dictation_start_state};

        if let Some(refusal) = version_refusal() {
            return Err(refusal.to_owned());
        }
        if let Some(why) = self.pane_refusal() {
            return Err(why.line(label));
        }
        let Some(dir) = self.dirs.get(ORCH) else {
            let why = format!("{ORCH} has no record directory ae can read");
            return Err(Refusal::NoSeat(why).line(label));
        };
        // Inside tmux the app's own server, as `pane` opens it; outside it,
        // the server the session records, as the pane view proves it.
        let server =
            (self.server.clone()).or_else(|| crate::session_launch::recorded_server_resolved(dir));
        let Some(server) = server else {
            return Err(Refusal::NoTmux.line(label));
        };
        // The pane's send lock, taken without waiting, before any read that
        // decides the start: no delivery runs from here until the client is
        // gone. Every proof below is made again under it.
        let first = super::proven_pane(&server, ORCH, &drawn.uuid, dir, drawn.seat())
            .map_err(|why| why.line(label))?;
        let Some(held) = crate::deliver::lock_target(dir, &first.pane, std::time::Duration::ZERO)
        else {
            return Err(
                "refused: another delivery to the orchestrator is in flight; no key was sent"
                    .to_owned(),
            );
        };
        let target = super::proven_pane(&server, ORCH, &drawn.uuid, dir, drawn.seat())
            .map_err(|why| why.line(label))?;
        if (&target.pane, &target.session_id) != (&first.pane, &first.session_id) {
            return Err(
                "refused: the orchestrator's pane changed while ae checked it; no key was sent"
                    .to_owned(),
            );
        }
        let slot = target.seat.slot.as_str();
        let tool = match crate::deliver::seat_tool(&server, dir, &target.pane, slot) {
            Some(tool) if tool.dictates() => tool,
            Some(tool) => {
                return Err(format!(
                    "refused: dictation is unsupported in {}; only Claude Code has a dictation ae drives",
                    tool.as_str()
                ));
            }
            None => {
                return Err("refused: dictation unavailable: the seat's tool is unknown".to_owned());
            }
        };
        if !crate::deliver::VoiceGate::of(dir, slot, Some(tool)).proved() {
            return Err(UNPROVED_LAUNCH.to_owned());
        }
        // Managed settings outrank this launch's own layer. The extra
        // directory is read once here; the worker asks again, on both, before
        // the first Space.
        let managed = crate::doors::claude_managed_test_root(crate::shape::current());
        let host = crate::dictate::managed_root();
        if let Some(line) = crate::dictate::managed_policy_refusal(host, managed.as_deref()) {
            return Err(line.to_owned());
        }
        let refused = |line: &str| Err(line.to_owned());
        let Some(frame) =
            crate::transport::capture_screen(&server, &target.pane, crate::tmux::Styling::Escapes)
        else {
            return refused("refused: dictation could not read the orchestrator's pane");
        };
        let plain = crate::deliver::region::plain_text(&frame);
        let state = dictation(&frame, tool);
        if state.active() {
            return refused("refused: a dictation already runs in the orchestrator's pane");
        }
        let box_read = crate::deliver::region::read(&frame, tool.input_model());
        if box_read.occupancy != crate::deliver::region::Occupancy::Idle {
            return refused(
                "refused: dictation starts only on an empty composer; the orchestrator's draft stays as it is",
            );
        }
        if state == Dictation::Unread {
            return refused("refused: dictation cannot read Claude's voice footer");
        }
        match dictation_start_state(&plain, tool) {
            HarnessState::Idle => {}
            HarnessState::Busy => {
                return refused("refused: dictation waits until Claude is idle; it is busy now");
            }
            _ => {
                return refused(
                    "refused: the orchestrator pane state is not recognized; no key was sent",
                );
            }
        }
        match crate::transport::observe_pane_proof(&server, &target.session_id, &target.pane) {
            Some(proven) => Ok(Start {
                server,
                proven,
                held,
                managed,
            }),
            None => refused(
                "refused: dictation could not prove the orchestrator's pane; no key was sent",
            ),
        }
    }

    /// Why the panel cannot open a pane now, or `None` while it is bound to
    /// the running orchestrator. The seat proof knows seats, not the panel's
    /// standing: a role census that failed leaves the pinned incarnation's
    /// seat facts valid. A known replaced or stopped incarnation takes the
    /// seat-open refusals' words; any other cause, its own line.
    fn pane_refusal(&self) -> Option<Refusal> {
        let why = self.panel_line()?;
        let Some(pin) = self.orch.panel.as_ref().and_then(Panel::pin) else {
            return Some(Refusal::NoSeat(why));
        };
        Some(match &self.orch.proof {
            loader::Proof::Gap(_) => Refusal::NoSeat(why),
            loader::Proof::Proven(uuid) if uuid != pin => Refusal::SessionReplaced,
            loader::Proof::Proven(_) | loader::Proof::Absent => Refusal::Stopped(ORCH.to_owned()),
        })
    }

    /// Open the orchestrator's pane as the chat's `/open` does, on the
    /// incarnation and seat `drawn` holds: the proof is made now, against that
    /// incarnation, never a fresh lookup by name, and only for a panel still
    /// bound to the running orchestrator ([`App::pane_refusal`]).
    fn pane_open(&mut self, drawn: &Drawn) {
        let label = drawn.focused.as_deref().unwrap_or(ORCH);
        let line = match self.pane_refusal() {
            Some(why) => Some(why.line(label)),
            None => self.open(ORCH, &drawn.uuid, drawn.seat(), label),
        };
        match line {
            Some(line) => self.pane_said(line),
            None => self.show(),
        }
    }

    /// Tell the outcome of a pane press: in the panel's lane while the panel
    /// is a chat, on the hint row while it is a status column, whose body
    /// draws no lane.
    fn pane_said(&mut self, line: String) {
        if self.panel_line().is_some() {
            self.flash = Some((line, Instant::now()));
        } else {
            self.notice(ORCH, line);
        }
        self.show();
    }

    /// A key the composer of the column that holds the keys takes.
    pub(super) fn compose_routed(&mut self, key: Key, origin: Instant) -> Option<()> {
        if self.panel_focused() && !self.orch.active {
            return self
                .in_panel(|app| app.compose(key, origin))
                .unwrap_or(Some(()));
        }
        self.compose(key, origin)
    }

    /// The reader a panel turn opened stands in the main column, which takes
    /// the keys; a full panel turns side so the file shows.
    pub(super) fn reader_to_main(&mut self) {
        self.set_full(false);
        self.focus_column(false);
    }

    /// The fold of one proof of the orchestrator: an awaiting panel binds the
    /// first proven incarnation; an open panel that lost its incarnation ends
    /// its own entry, never HELD and never the main column's; a home or
    /// handed-over view opens the panel.
    pub(super) fn proved(&mut self, proof: loader::Proof, now: i64) {
        self.orch.proof = proof;
        self.orch.answered = true;
        if let Some(panel) = self.orch.panel.as_mut()
            && matches!(panel.bind, Bind::Awaiting { .. })
            && let loader::Proof::Proven(uuid) = &self.orch.proof
        {
            panel.bind = Bind::Live(uuid.clone());
        }
        let opening = std::mem::take(&mut self.orch.opening);
        let homed = matches!(
            opening,
            Opening::Home | Opening::Restore(_, _, true) | Opening::Saved(_, true)
        );
        let current = self.orch.panel.as_ref();
        // The saved view is still the one the human's first act has not
        // overtaken, and no other incarnation holds the panel.
        let kept =
            |uuid: &String| !self.touched && current.is_none_or(|open| open.pin() == Some(uuid));
        // A home that runs no seat opens nothing: O asks for it.
        match (opening, &self.orch.proof) {
            (Opening::Restore(view, at, _), loader::Proof::Proven(uuid))
                if view.id == *uuid
                    && !self.touched
                    && handover::fresh(at, now)
                    && current.is_none_or(|panel| panel.pin() == Some(uuid)) =>
            {
                self.open_panel(view.mode == PanelMode::Full);
                if let Some(panel) = self.orch.panel.as_mut() {
                    panel.full = view.mode == PanelMode::Full;
                    panel.focused = view.mode != PanelMode::SideMain;
                    panel.column.chat.pages = view.pages;
                    panel.column.chat.rows = view.rows;
                    panel.column.restored = true;
                }
            }
            (Opening::Saved(Some(view), _), loader::Proof::Proven(uuid)) if kept(uuid) => {
                let same = view.id == *uuid;
                self.open_panel(view.mode == PanelMode::Full);
                if let Some(open) = self.orch.panel.as_mut() {
                    open.full = view.mode == PanelMode::Full;
                    open.focused = view.mode != PanelMode::SideMain;
                    // The scroll is a hint for the incarnation it was made on:
                    // another incarnation starts at its newest turn.
                    if same {
                        open.column.chat.pages = view.pages;
                        open.column.chat.rows = view.rows;
                        open.column.restored = true;
                    }
                }
            }
            // A panel left closed stays closed, also for a home on the seat.
            (Opening::Saved(None, _), loader::Proof::Proven(uuid)) if kept(uuid) => {}
            (_, proof) if homed && *proof != loader::Proof::Absent => self.open_panel(true),
            (Opening::Handed(id), loader::Proof::Proven(uuid)) if id == *uuid => {
                self.open_panel(true);
            }
            _ => {}
        }
        if self.orch.panel.is_some() {
            self.end_inert_panel_entry();
            self.in_panel(Self::show);
        }
    }

    /// Whether a mouse event lands on the panel in the frame it is resolved
    /// against: the one on screen, or the one a delayed press was made on.
    pub(super) fn on_panel(&self, mouse: Mouse) -> bool {
        (self.layout.panel)
            .is_some_and(|cells| cells.contains(Position::new(mouse.column, mouse.row)))
    }

    /// Ask the reader to open this state root's `ae web` in the browser,
    /// signed in. Its answer is the hint row's line.
    pub(super) fn open_web(&self) -> bool {
        if let Some(ask) = &self.ask {
            let _ = ask.send(loader::Request::OpenWeb);
        }
        true
    }

    /// A mouse event on the open panel: its button, mode label and gear act
    /// on the app; a press gives it the keys, and the rest is its chat's.
    pub(super) fn panel_route(&mut self, mouse: Mouse, fresh: bool) -> bool {
        // Any press ends a HELD entry, as in the main column's `click`.
        if mouse.kind == MouseKind::Click {
            self.held = None;
        }
        let hit = (self.orch.panel.as_ref())
            .filter(|_| mouse.kind == MouseKind::Click)
            .and_then(|panel| panel.column.layout.hit(mouse));
        match hit {
            Some(draw::Hit::Orchestrator) => {
                self.toggle_panel();
                return true;
            }
            Some(draw::Hit::PanelMode) => return self.flip_panel(),
            Some(draw::Hit::PanelPane) => return self.pane_click(),
            Some(draw::Hit::PanelMic) => return self.mic_click(),
            Some(draw::Hit::PanelWeb) => return self.open_web(),
            Some(draw::Hit::Settings) => {
                self.open_settings();
                return true;
            }
            Some(draw::Hit::TopicsFold) => return self.fold_topics(),
            Some(draw::Hit::DetailFold) => return self.fold_detail(),
            _ => {}
        }
        if let Some(acted) = self.topics_mouse(mouse) {
            return acted;
        }
        if mouse.kind == MouseKind::Click {
            // A press on the chat gives it the keys a topic column held.
            self.focus_topic(None);
            self.focus_column(true);
        }
        self.in_panel(|app| app.route(mouse, fresh))
            .unwrap_or(false)
            || mouse.kind == MouseKind::Click
    }

    /// Whether the panel stands over the whole frame bound to its running
    /// seat: the one state the topic columns read and draw in. A panel that
    /// lost or never proved its seat is a status column even while it keeps
    /// its pin, and a side panel or its narrow fallback has no topic column.
    pub(super) fn topics_bound(&self) -> bool {
        self.orch.panel.as_ref().is_some_and(|panel| panel.full) && self.panel_line().is_none()
    }

    /// The newest topic read, while the panel is [`App::topics_bound`] and
    /// the read is of the incarnation the panel is pinned to. `None` stands
    /// no topic column, and the frame is the one it was without topics.
    fn topic_read(&self) -> Option<&topics::TopicRead> {
        if !self.topics_bound() {
            return None;
        }
        let pin = self.orch.panel.as_ref().and_then(Panel::pin)?;
        (self.orch.topics.read.as_ref()).filter(|read| read.seat.as_deref() == Some(pin))
    }

    /// The topic the panel's chat shows the turns of: the one the topic
    /// columns select, while [`App::topic_read`] answers. `None` shows the
    /// whole chat: a side panel and a status column have no topic view, and
    /// the selection stays for the full one.
    pub(super) fn topic_filter(&self) -> Option<&str> {
        self.topic_read()?;
        self.orch.topics.selected.as_deref()
    }

    /// Move the panel's chat to the topic it stands under now. When that
    /// changed, the chat shows its newest turn and drops the turn mark, and
    /// the turns of every panel frame drawn before are gone
    /// ([`App::turns_gone`]). A draft is untouched. While the panel's column
    /// is in the app's fields nothing changes the topic, so it waits for the
    /// main column to be back.
    pub(super) fn sync_filter(&mut self) {
        if self.orch.active {
            return;
        }
        let filter = self.topic_filter().map(str::to_owned);
        if filter == self.orch.topics.applied {
            return;
        }
        self.orch.topics.applied = filter;
        self.orch.topics.cuts = self.orch.topics.cuts.wrapping_add(1);
        if let Some(panel) = self.orch.panel.as_mut() {
            panel.column.chat.rewind();
            self.model.reshaped();
        }
    }

    /// Whether the turns of the layout in the app's fields are gone: the
    /// panel's, drawn before its chat last moved to another topic. A press or
    /// a turn step through it could reach a turn the chat no longer shows. Its
    /// other targets, the topic rows among them, still answer for their own
    /// frame.
    pub(super) const fn turns_gone(&self) -> bool {
        self.orch.active && self.layout.cuts != self.orch.topics.cuts
    }

    /// `a` while the chat stands under a topic: select All. Whether the
    /// selection changed.
    pub(super) fn clear_topic(&mut self) -> bool {
        let cleared = self.orch.topics.select(None);
        self.sync_filter();
        cleared
    }

    /// Whether the topic column `side` stands: the human has not folded it,
    /// and [`App::topic_read`] lists a topic, or for the detail a topic or a
    /// decision. A read with neither stands no column.
    pub(super) fn stands(&self, side: Side) -> bool {
        let folded = self.orch.topics.folded;
        self.topic_read().is_some_and(|read| {
            let listed = topics::count(&read.column) > 0;
            match side {
                Side::List => !folded.list && listed,
                Side::Detail => !folded.detail && (listed || !read.column.decide.is_empty()),
            }
        })
    }

    /// The topic columns the full panel stands; while both do, the side the
    /// one slot of a narrow frame shows.
    fn topic_sides(&self) -> Sides {
        match (self.stands(Side::List), self.stands(Side::Detail)) {
            (true, true) => Sides::Both(self.orch.topics.slot),
            (true, false) => Sides::List,
            (false, true) => Sides::Detail,
            (false, false) => Sides::None,
        }
    }

    /// Whether the topic column `side` can take the panel's keys: it stands,
    /// and the frame the panel last drew in is big enough for a topic column.
    /// From 92 to 135 columns both can, the slot showing the one that has them.
    fn reachable(&self, side: Side) -> bool {
        self.stands(side) && draw::topics_fit(self.orch.topics.area)
    }

    /// The topic column that holds the panel's keys: the one the human gave
    /// them to, while it is [`App::reachable`] and the panel holds the keys.
    pub(super) fn topic_focus(&self) -> Option<Side> {
        (self.orch.topics.focus).filter(|side| self.panel_focused() && self.reachable(*side))
    }

    /// Give the panel's keys to the topic column `side`, `None` to its chat.
    /// A column that takes them is the one the slot of a narrow frame shows
    /// from then on.
    fn focus_topic(&mut self, side: Option<Side>) {
        let kept = &mut self.orch.topics;
        kept.focus = side;
        if let Some(side) = side {
            kept.slot = side;
        }
    }

    /// Tell the reader whether the topic columns want their read: while the
    /// panel is [`App::topics_bound`], the list or the detail not folded, no
    /// settings overlay covering the frame and the frame of `area` at the
    /// app's floor. A frame too small for them still reads, so its header can
    /// say what they need. Said on a change only, and counted said once it
    /// was sent.
    pub(super) fn tell_topics(&mut self, area: ratatui_core::layout::Rect) {
        let folded = self.orch.topics.folded;
        let wanted = self.topics_bound()
            && !(folded.list && folded.detail)
            && !self.model.settings_open()
            && draw::floor_met(area);
        if wanted == self.orch.topics.told {
            return;
        }
        let sent = (self.ask.as_ref())
            .is_some_and(|ask| ask.send(loader::Request::Topics(wanted)).is_ok());
        if sent {
            self.orch.topics.told = wanted;
        }
    }

    /// One read of the topic columns landed. One that adds or drops a column
    /// moves the chat's cells, so a selection they drew ends; one that drops
    /// the selected topic gives the whole chat back.
    pub(super) fn topics_landed(&mut self, read: topics::TopicRead) {
        let before = self.topic_sides();
        self.orch.topics.land(read);
        if self.topic_sides() != before {
            self.model.reshaped();
        }
        self.sync_filter();
    }

    /// `T` and the header's list control: fold the topic list away, or show
    /// it again, for the rest of this run. Whether the frame is due.
    pub(super) fn fold_topics(&mut self) -> bool {
        self.fold_side(Side::List)
    }

    /// `D` and the header's detail control: fold the topic detail away, or
    /// show it again, for the rest of this run. Whether the frame is due.
    pub(super) fn fold_detail(&mut self) -> bool {
        self.fold_side(Side::Detail)
    }

    /// Show All in the detail, as the row of untagged decisions asks: unfold it,
    /// give it the slot of a narrow frame, and the keys unless a draft has them.
    fn open_decisions(&mut self) -> bool {
        let before = self.topic_sides();
        let kept = &mut self.orch.topics;
        kept.select(None);
        (kept.folded.detail, kept.slot) = (false, Side::Detail);
        if self.topic_sides() != before {
            self.model.reshaped();
        }
        self.sync_filter();
        if !self.composing() && self.reachable(Side::Detail) {
            self.focus_topic(Some(Side::Detail));
        }
        true
    }

    /// Fold the topic column `side` away or show it again; folding the one
    /// that holds the panel's keys gives them to the chat.
    fn fold_side(&mut self, side: Side) -> bool {
        let before = self.topic_sides();
        let folded = &mut self.orch.topics.folded;
        match side {
            Side::List => folded.list = !folded.list,
            Side::Detail => folded.detail = !folded.detail,
        }
        if self.orch.topics.focus == Some(side) {
            self.focus_topic(None);
        }
        if self.topic_sides() != before {
            self.model.reshaped();
        }
        true
    }

    /// A key while the full panel offers its topic columns and holds the
    /// keys: `Tab` moves them round the chat and each column that stands,
    /// and a column that holds them takes its own. The arrows and the page
    /// keys step the list's selection, which the detail and the chat follow
    /// at once, or scroll the detail; `Enter` moves the keys from the list
    /// into the detail, `Esc` gives them to the chat. None of them sends or
    /// touches the draft, and only a new selection moves the chat. `None` for
    /// a key that acts as it does while the chat holds the keys.
    pub(super) fn column_key(&mut self, key: &Key) -> Option<bool> {
        if !self.panel_focused() || !self.topics_bound() {
            return None;
        }
        let focus = self.topic_focus();
        if *key == Key::Tab {
            let next = topics::next_focus(focus, |side| self.reachable(side));
            if next == focus {
                return None;
            }
            self.focus_topic(next);
            return Some(true);
        }
        let side = focus?;
        match key {
            Key::Escape => {
                self.focus_topic(None);
                return Some(true);
            }
            Key::Enter if side == Side::List && self.reachable(Side::Detail) => {
                self.focus_topic(Some(Side::Detail));
                return Some(true);
            }
            Key::Enter => return Some(false),
            _ => {}
        }
        let layout = &self.orch.panel.as_ref()?.column.layout;
        let (shown, max) = match side {
            Side::List => (layout.topics_page, layout.topics_max),
            Side::Detail => (layout.detail_page, layout.detail_max),
        };
        // A detail page keeps one row of the last in sight.
        let page = match side {
            Side::List => shown,
            Side::Detail => shown.saturating_sub(1),
        };
        let page = isize::try_from(page.max(1)).unwrap_or(isize::MAX);
        let by = match key {
            Key::Up => -1,
            Key::Down => 1,
            Key::PageUp => -page,
            Key::PageDown => page,
            _ => return None,
        };
        let kept = &mut self.orch.topics;
        let moved = match side {
            Side::List => kept.step(by, shown.max(1)),
            Side::Detail => kept.scroll(by, max),
        };
        self.sync_filter();
        Some(moved)
    }

    /// `j` and `k` while a topic column holds the panel's keys: the column's
    /// Down and Up. `None` for any other byte, or while the chat holds them.
    pub(super) fn column_byte(&mut self, byte: u8) -> Option<bool> {
        let key = match byte {
            b'j' => Key::Down,
            b'k' => Key::Up,
            _ => return None,
        };
        self.topic_focus()?;
        self.column_key(&key)
    }

    /// A mouse event on the cells a topic column drew in the frame resolved
    /// against, `None` off them: the wheel scrolls that column. A click on the
    /// list's heading selects All, on a topic's row the topic that frame drew
    /// there (All once the newest read no longer lists it), on the `Quiet,
    /// parked` row opens or closes that fold; and a click gives the panel's
    /// keys to its column, unless the chat writes a draft, which keeps them.
    /// No click, wheel or menu press there reaches the chat. A drag and a
    /// release go on to the chat, which ends a selection it started. Whether
    /// the frame is due.
    fn topics_mouse(&mut self, mouse: Mouse) -> Option<bool> {
        if matches!(mouse.kind, MouseKind::Drag | MouseKind::Release) {
            return None;
        }
        let layout = &self.orch.panel.as_ref()?.column.layout;
        let at = Position::new(mouse.column, mouse.row);
        let on =
            |cells: Option<ratatui_core::layout::Rect>| cells.is_some_and(|rect| rect.contains(at));
        let side = if on(layout.topics) {
            Side::List
        } else if on(layout.detail) {
            Side::Detail
        } else {
            return None;
        };
        let (hit, list_max, detail_max) = (layout.hit(mouse), layout.topics_max, layout.detail_max);
        let kept = &mut self.orch.topics;
        let notch = isize::try_from(topics::WHEEL_ROWS).unwrap_or(isize::MAX);
        match mouse.kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let by = if mouse.kind == MouseKind::WheelUp {
                    -notch
                } else {
                    notch
                };
                Some(match side {
                    Side::List => {
                        let top = kept.top.saturating_add_signed(by).min(list_max);
                        std::mem::replace(&mut kept.top, top) != top
                    }
                    Side::Detail => kept.scroll(by, detail_max),
                })
            }
            MouseKind::Click => {
                match hit {
                    Some(draw::Hit::TopicsQuiet) => kept.quiet = !kept.quiet,
                    Some(draw::Hit::TopicsAll) => {
                        kept.select(None);
                    }
                    Some(draw::Hit::TopicsUntagged) => return Some(self.open_decisions()),
                    Some(draw::Hit::Topic(slug)) => {
                        kept.select(Some(slug));
                    }
                    _ => {}
                }
                self.sync_filter();
                if !self.composing() && self.reachable(side) {
                    self.focus_topic(Some(side));
                }
                Some(true)
            }
            _ => Some(false),
        }
    }

    /// The topic columns' rows for the frame of `area` the panel stands in
    /// as `columns`: the list's built for it, the detail's lent by the shelf
    /// and built only for cells the frame gives the detail.
    fn topic_rows(
        &mut self,
        area: ratatui_core::layout::Rect,
        columns: model::Columns,
    ) -> topics::Lent {
        let quiet = self.orch.topics.quiet;
        let list = (self.topic_read())
            .filter(|_| self.stands(Side::List))
            .map(|read| {
                (
                    topics::rows(&read.column, quiet),
                    topics::count(&read.column),
                )
            });
        let detail = self.stands(Side::Detail);
        let (bound, focus) = (self.topics_bound(), self.topic_focus());
        let room = draw::detail_room(area, columns).filter(|_| detail);
        let kept = &mut self.orch.topics;
        let rows = room.map(|room| kept.detail(room, Timestamp::now()));
        topics::Lent {
            bound,
            folded: kept.folded,
            list,
            top: kept.top,
            selected: kept.selected.clone(),
            detail,
            rows,
            detail_top: kept.detail_top,
            focus,
        }
    }

    /// The chat in the app's fields as a panel frame draws its turns: each
    /// turn's key, fold key, whether it shows whole and whether it went
    /// through, and under a topic the cut that shows its turns alone, with
    /// those cut in step.
    fn panel_turns(&mut self) -> PanelTurns {
        let keys = self.keys();
        let (folds, open, sent) = self.fold_state();
        let slug = self.topic_filter().map(str::to_owned);
        let only = slug.map(|slug| self.orch.topics.sift(&self.lane, &slug, &self.notices));
        match only {
            Some(only) => PanelTurns {
                keys: only.cut(&keys).into(),
                folds: only.cut(&folds),
                open: only.cut(&open),
                sent: only.cut(&sent),
                only: Some(only),
            },
            None => PanelTurns {
                keys,
                folds,
                open,
                sent,
                only: None,
            },
        }
    }

    /// Take back what [`App::topic_rows`] lent the frame, and keep each topic
    /// column's scroll at a row the frame just drawn still reaches.
    fn keep_topics(&mut self, lent: topics::Lent) {
        if let Some(rows) = lent.rows {
            self.orch.topics.keep(rows);
        }
        if let Some(panel) = self.orch.panel.as_ref() {
            let (layout, kept) = (&panel.column.layout, &mut self.orch.topics);
            kept.top = kept.top.min(layout.topics_max);
            kept.detail_top = kept.detail_top.min(layout.detail_max);
        }
    }

    /// Draw the open panel over its cells of `buf`, from its own column; a
    /// panel the main column covers draws nothing and sees no turn.
    pub(super) fn frame_panel(&mut self, buf: &mut Buffer) {
        // A topic column the frame can no longer stand gives the keys back.
        self.orch.topics.area = buf.area;
        if let Some(side) = self.orch.topics.focus
            && !self.reachable(side)
        {
            self.focus_topic(None);
        }
        // A mode or a seat that changed since the last frame changes the
        // chat's topic with it.
        self.sync_filter();
        let mut columns = self.columns();
        if draw::panel_area(buf.area, self.model.split(), columns).is_none() {
            return;
        }
        columns.drawing_panel = true;
        let main = self.model.columns();
        // The panel wears the look and the clock the main column wears: the
        // orchestrator is no listed session, so its own column reads none.
        let (look, zone) = self.dressed();
        let zone = zone.map(str::to_owned);
        let pin = self.orch.panel.as_ref().and_then(Panel::pin);
        let mic = (self.orch.voice.as_ref())
            .filter(|(id, _)| pin == Some(id.as_str()))
            .map(|(_, mic)| *mic);
        let steer = self.panel_steer(buf.area).map(str::to_owned);
        // The topic columns' rows: the list's, and the detail's lent for
        // this frame.
        let lent = self.topic_rows(buf.area, columns);
        let cursor = self.in_panel(|app| {
            app.show();
            app.model.set_columns(columns);
            let area = buf.area;
            let size = app.draft_size(area, columns, steer.as_deref());
            let shown = app.shown_input().map(|i| (i.bare_view(size), i.draft()));
            (app.draft_view, app.draft) = shown.unwrap_or_default();
            let turns = app.panel_turns();
            // A panel bound to no running seat is a status column: it draws
            // no session, so never a stopped one.
            let bound = app.panel_line().is_none();
            let entry = app.entry(ORCH).filter(|_| bound);
            let screen = draw::Screen {
                fleet: &app.fleet,
                model: &app.model,
                overview: &app.overview,
                selected: entry,
                pair: &app.pair,
                agents: app.facts.get(ORCH).filter(|_| bound),
                lane: turns.only.as_ref().map_or(&app.lane, |only| &only.lane),
                composer: app.composer(),
                look,
                zone: zone.as_deref(),
                now: Timestamp::now(),
            };
            let dest = app.destination(ORCH);
            let target = app.target(ORCH);
            let work = fleet::Work::of(&app.world);
            let wait = draw::Wait {
                attention: app.needy_agents(),
                dead: None,
                fleet: !app.fleeted,
                lane: app.loading,
                keys: &turns.keys,
                folds: &turns.folds,
                open: &turns.open,
                sent: &turns.sent,
                dest: dest.as_ref().map(draw::Dest::of),
                target: bound.then(|| (&target, app.target_look(ORCH, look.as_ref()))),
                confirming: false,
                md: Some(&app.md),
                work: Some(&work),
                mic: mic.filter(|_| bound),
                orchestrator: None,
                topics: lent.frame().map(|frame| topics::TopicFrame {
                    chat: turns.only.as_ref(),
                    ..frame
                }),
                steer: steer.as_deref(),
            };
            let drawn = draw::draw_panel(&screen, wait, buf);
            let replaced = std::mem::replace(&mut app.layout, drawn);
            // Its `pane` word opens what this frame read, whatever a later
            // read changes.
            app.layout.pane = bound.then(|| app.pane_target()).flatten();
            app.layout.addressed = app.painted(dest).filter(|_| bound);
            app.layout.cuts = app.orch.topics.cuts;
            app.frames.push(replaced, Instant::now());
            app.settle_chat_scroll();
            app.drawn = Some(app.freeze(ORCH));
            app.model.set_columns(main);
            (
                app.layout.cursor,
                app.layout.panel,
                app.layout.links.clone(),
            )
        });
        let (cursor, cells, links) = cursor.unwrap_or_default();
        if let Some(cursor) = cursor {
            self.layout.cursor = Some(cursor);
        }
        self.keep_topics(lent);
        self.layout.panel = cells;
        // The panel drew into this frame's cells, so its runs are already in
        // the frame's coordinates, and the backend wraps what the frame
        // carries: the panel's links join it, and a run the main column drew
        // on a cell the panel now covers goes, or the terminal would open that
        // link from the panel's text.
        if let Some(cells) = cells {
            self.layout.uncover(cells);
            self.layout.cover_targets(cells);
        }
        self.layout.links.extend(links);
        self.layout.panel_border(buf, self.model.split(), columns);
    }
}

/// The panel mic's word for `pane`, the main seat of the session `dir`
/// records: from the seat's tool and one fresh capture.
pub(super) fn mic_read(
    server: &crate::inventory::ServerId,
    dir: &std::path::Path,
    pane: &str,
) -> draw::Mic {
    use crate::harness_state::{Dictation, dictation};

    let tool = match crate::deliver::seat_tool(server, dir, pane, "main") {
        Some(tool) if tool.dictates() => tool,
        Some(_) => return draw::Mic::Unsupported,
        None => return draw::Mic::Unknown,
    };
    // The styled capture itself: its runs tell interim text from the
    // waveform after it, which its printed rows cannot.
    let frame = crate::transport::capture_screen(server, pane, crate::tmux::Styling::Escapes);
    match frame.map(|frame| dictation(&frame, tool)) {
        Some(Dictation::Holding | Dictation::Tapping) => draw::Mic::Recording,
        Some(Dictation::Warming | Dictation::Transcribing) => draw::Mic::Pending,
        Some(Dictation::Clear | Dictation::Unread) | None => draw::Mic::Unknown,
    }
}

#[cfg(test)]
mod dictation_lines {
    use super::{Finish, HoldOutcome, Settle, SidecarLost, finish_line, version_refusal};
    use crate::dictate::{Doubt, Lapse};
    use crate::tmux::control::HookRefusal;

    /// Lead ruling: the activation kills the version gate's `!` mutant with a
    /// test. This version answers no click with its inactive line.
    #[test]
    fn this_version_dictates_past_its_own_refusal() {
        assert_eq!(version_refusal(), None);
    }

    /// The oracle is the frozen app acceptance (`tests/it/deliver/d54_voice.rs`)
    /// and the lead's rulings: each line says only what ae observed.
    #[test]
    fn each_ending_says_what_ae_observed_and_nothing_more() {
        let held = |outcome, settled| finish_line(Finish::Held { outcome, settled });
        let lapsed = HoldOutcome::Lapsed {
            why: Lapse::Stopped,
            spaces: 2,
        };
        let line = |line: Option<&str>| line.map(str::to_lowercase).unwrap_or_default();
        let unstarted = |visible| HoldOutcome::Unstarted {
            why: Lapse::NotRecording,
            visible,
        };
        assert!(line(held(unstarted(true), None)).contains(
            "claude showed no hold warmup; two spaces may stay in the orchestrator input"
        ));
        assert!(line(held(unstarted(false), None)).starts_with("refused: dictation did not start"));
        assert_eq!(
            held(lapsed, Some(Settle::Inserted)),
            Some("dictation: the text is in the orchestrator input, not sent")
        );
        assert!(
            line(held(lapsed, Some(Settle::Empty)))
                .contains("no text is visible in the orchestrator input")
        );
        for unproved in [Some(Settle::Unproved(Doubt::NoTranscribing)), None] {
            let said = line(held(lapsed, unproved));
            assert!(said.contains("ae could not verify the result"), "{said}");
            assert!(said.contains("check the orchestrator input"), "{said}");
        }
        assert_eq!(finish_line(Finish::Abandoned), None);
        assert_eq!(
            finish_line(Finish::NotAttached(SidecarLost::Hooks(HookRefusal::Unread))),
            Some("refused: dictation cannot attach safely with these tmux hooks (docs/app.md)"),
            "d54-nav's hook notice wording"
        );
        assert!(
            line(finish_line(Finish::NotAttached(SidecarLost::Timeout)))
                .ends_with("no key was sent")
        );
        let every = [
            held(unstarted(true), None),
            held(unstarted(false), None),
            held(lapsed, Some(Settle::Inserted)),
            held(lapsed, Some(Settle::Empty)),
            held(lapsed, None),
        ];
        for said in every.map(line) {
            assert!(!said.contains("nothing was sent"), "{said}");
            assert!(!said.contains("relaunch"), "{said}");
        }
    }
}

#[cfg(test)]
mod entry_words {
    use super::{App, Bind, loader};

    /// An awaiting panel says "waiting for the orchestrator seat": the entry
    /// shows the label inside the words, and the label alone when they do not
    /// fit.
    #[test]
    fn the_awaiting_words_wear_the_label_inside_the_line() {
        let mut app = App::new(Some("api".to_owned()), None, None, None);
        app.orch.answered = true;
        app.orch.proof = loader::Proof::Absent;
        app.toggle_panel();
        let panel = app.orch.panel.as_ref().expect("an open panel");
        assert!(matches!(panel.bind, Bind::Awaiting { .. }));
        let label = "ae orchestrator".to_owned();
        let said = "waiting for the ae orchestrator seat".to_owned();
        assert_eq!(app.entry_says(), (said, label));
    }

    /// Brief ruling 3: the entry shows an absent orchestrator and how to start
    /// it, in the words the panel says it in, and names it once.
    #[test]
    fn the_entry_says_why_none_runs_once_and_only_after_a_proof() {
        let mut app = App::new(Some("api".to_owned()), None, None, None);
        let name = "ae orchestrator".to_owned();
        let bare = (name.clone(), name.clone());
        assert_eq!(app.entry_says(), bare, "before any proof it says nothing");
        app.orch.answered = true;
        let lost = (
            "ae orchestrator stopped; O starts it".to_owned(),
            "ae orchestrator  O starts it".to_owned(),
        );
        assert_eq!(app.entry_says(), lost);
        app.orch.proof = loader::Proof::Gap("no answer".to_owned());
        let unproven = "ae orchestrator unproven: no answer".to_owned();
        assert_eq!(app.entry_says(), (unproven, name.clone()));
        app.toggle_panel();
        let panel = app.orch.panel.as_mut().expect("an open panel");
        panel.bind = Bind::Line("claude not found".to_owned());
        let named = "ae orchestrator  claude not found".to_owned();
        assert_eq!(app.entry_says(), (named, name));
    }

    /// The label stands once: a line that already says it is not labelled
    /// again, a mention inside another word is no mention, and the first whole
    /// word takes the label.
    #[test]
    fn the_label_stands_once_in_a_line() {
        let said = |line: &str| super::labelled(line);
        let refused = "ae orchestrator: no profile for the seat";
        assert_eq!(said(refused).as_deref(), Some(refused));
        let started = format!("orchestrator not started: {refused}");
        let both = format!("ae {started}");
        assert_eq!(said(&started), Some(both), "the first bare word takes it");
        let behind = format!("see ae orchestrator, not {started}");
        assert_eq!(said(&behind), Some(behind.clone()), "a label already there");
        assert_eq!(
            said("wait for orchestrator"),
            Some("wait for ae orchestrator".to_owned())
        );
        for line in [
            "see orchestrator.config",
            "the orchestrators",
            "no-orchestrator",
            "x/orchestrator",
            "a.orchestrator",
        ] {
            assert_eq!(said(line), None, "{line}");
        }
        assert_eq!(
            said("a_orchestrator then orchestrator."),
            Some("a_orchestrator then ae orchestrator.".to_owned()),
            "a trailing full stop ends the word"
        );
        assert_eq!(
            said("the 'orchestrator' seat"),
            Some("the 'ae orchestrator' seat".to_owned()),
            "a quote ends the word"
        );
    }

    /// The seat ask's failure line names the session already: the entry shows
    /// it under the label once, and one that names it inside another word gets
    /// the label before it.
    #[test]
    fn a_failure_line_that_names_the_label_is_not_labelled_twice() {
        let mut app = App::new(Some("api".to_owned()), None, None, None);
        app.orch.answered = true;
        app.orch.proof = loader::Proof::Absent;
        app.toggle_panel();
        let name = "ae orchestrator".to_owned();
        let why = "ae orchestrator: no profile for the seat";
        app.seated(1, loader::Said::Waiting(Some(why.to_owned())));
        assert_eq!(app.entry_says(), (why.to_owned(), name.clone()));
        let config = "bad orchestrator.config".to_owned();
        app.seated(1, loader::Said::Waiting(Some(config.clone())));
        assert_eq!(app.entry_says(), (format!("{name}  {config}"), name));
    }
}
