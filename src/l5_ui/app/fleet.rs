//! The sidebar's rows: one per session, in fleet order, two lines each.
//!
//! PURE. Every fact comes from an owner that already computed it: the world
//! `ae list` reads, the picker's seat facts, the needs Section the chat shows,
//! the fleet order the status strip draws.

use std::collections::BTreeMap;

use crate::attention::Reason;
use crate::console::needs::{Section, Verdict};
use crate::digest::{SessionEntry, Status};
use crate::listing::World;
use crate::theme::{FleetOrder, FleetRow, Mark, picker_glyph};
use crate::time::Timestamp;
use crate::tmux::PickerAgent;

/// What is known of a session's seats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Facts {
    /// The watchdog's published roster, with the session's tmux id.
    Seats {
        /// The tmux session id, `$n`.
        id: String,
        /// The seats, as the picker reads them.
        agents: Vec<PickerAgent>,
    },
    /// The session runs on another tmux server.
    OtherServer,
    /// A missing picker row and no proof of a different socket.
    Unconfirmed,
    /// The session publishes no roster fact.
    NotPublished,
}

/// The sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fleet {
    pub rows: Vec<Row>,
    /// The session this app was opened for, when the fleet holds it.
    pub home: Option<String>,
}

/// One session's two lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The sidebar's own 1-based index.
    pub index: usize,
    pub mark: Mark,
    pub needy: bool,
    /// Open requests past the unanswered threshold and not accepted; `None`
    /// when the journal read was not complete.
    pub unanswered: Option<usize>,
    pub counts: Counts,
    pub line2: Line2,
    pub home: bool,
}

/// The right side of line 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Counts {
    /// Mark, blocked, count: urgency order, non-zero only.
    Marks(Vec<(Mark, bool, usize)>),
    /// No seat facts: drawn `?`.
    Unknown,
    /// The session is stopped.
    Stopped,
}

/// Line 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line2 {
    Question {
        text: String,
        age_secs: Option<i64>,
    },
    SeatDown,
    Goal {
        text: String,
        age_secs: Option<i64>,
    },
    NoGoal,
    NotRunning {
        seats: usize,
        stopped_secs: Option<i64>,
    },
}

impl Row {
    /// Whether this row is a stopped session.
    pub(super) fn is_stopped(&self) -> bool {
        matches!(self.counts, Counts::Stopped)
    }
}

impl Fleet {
    /// These rows in the order `names` lists them, any row it omits after them
    /// in its own order, `index` renumbered to the new places.
    #[must_use]
    pub fn arranged(mut self, names: &[String]) -> Self {
        self.rows.sort_by_key(|row| {
            names
                .iter()
                .position(|name| *name == row.name)
                .unwrap_or(usize::MAX)
        });
        self.renumber();
        self
    }

    /// This fleet without its stopped sessions, `index` renumbered, and those
    /// rows apart in their order. A home among them is no longer the fleet's.
    #[must_use]
    pub(super) fn without_stopped(mut self) -> (Self, Vec<Row>) {
        let (stopped, running): (Vec<Row>, Vec<Row>) =
            self.rows.into_iter().partition(Row::is_stopped);
        self.rows = running;
        self.renumber();
        if self
            .home
            .as_deref()
            .is_some_and(|home| stopped.iter().any(|row| row.name == home))
        {
            self.home = None;
        }
        (self, stopped)
    }

    /// This fleet with `stopped` rows after its own, `index` renumbered, and
    /// `home` its home again when a row of the fleet is it.
    #[must_use]
    pub(super) fn with_stopped(mut self, stopped: Vec<Row>, home: Option<&str>) -> Self {
        self.rows.extend(stopped);
        self.renumber();
        self.home = home
            .filter(|home| self.rows.iter().any(|row| row.name == *home))
            .map(str::to_owned);
        self
    }

    fn renumber(&mut self) {
        for (at, row) in self.rows.iter_mut().enumerate() {
            row.index = at + 1;
        }
    }
}

/// The sidebar's rows: running sessions in the human's `fleet_order` pins,
/// then the rest by the newest AI answer to the human, newest first
/// (`answer_epoch`); a session never answered after them in creation order;
/// then stopped ones as the picker sorts them — dated by `last_live` newest
/// first, undated after, ties by name. The proved orchestrator role `holder`
/// is never a row, running or stopped, pinned or not, under whatever name it
/// holds the role: it has its own panel ([`orchestrator`]). Every other
/// session is an ordinary row, an `orchestrator` namesake without the role
/// included.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "one fleet fold: the world, the proved role holder and each per-session fact table"
)]
pub fn rows(
    world: &World,
    holder: Option<&str>,
    facts: &BTreeMap<String, Facts>,
    last_live: &BTreeMap<String, i64>,
    order: &FleetOrder,
    needs: &BTreeMap<String, Section>,
    home: Option<&str>,
    now: Timestamp,
) -> Fleet {
    let (stopped, running): (Vec<&SessionEntry>, Vec<&SessionEntry>) = world
        .sessions
        .iter()
        .filter(|entry| Some(entry.name.as_str()) != holder)
        .partition(|entry| entry.status == Status::Stopped);
    let strip: Vec<FleetRow> = running
        .iter()
        .map(|entry| FleetRow {
            name: entry.name.clone(),
            id: match facts.get(&entry.name) {
                Some(Facts::Seats { id, .. }) => id.clone(),
                _ => String::new(),
            },
            mark: Mark::Idle,
            current: false,
        })
        .collect();
    let mut stopped = stopped;
    stopped.sort_by(|left, right| {
        let moment = |entry: &SessionEntry| last_live.get(&entry.name).copied();
        moment(right)
            .cmp(&moment(left))
            .then_with(|| left.name.cmp(&right.name))
    });
    let (pinned, mut rest): (Vec<&SessionEntry>, Vec<&SessionEntry>) =
        crate::theme::ordered_fleet_rows(&strip, order)
            .into_iter()
            .filter_map(|row| running.iter().find(|entry| entry.name == row.name))
            .partition(|entry| order.place(&entry.name) != usize::MAX);
    rest.sort_by_key(|entry| std::cmp::Reverse(entry.answer_epoch));
    let ordered = pinned
        .into_iter()
        .chain(rest)
        .chain(stopped.iter().copied());
    let empty = Section::default();
    let rows: Vec<Row> = ordered
        .enumerate()
        .map(|(at, entry)| {
            let section = needs.get(&entry.name).unwrap_or(&empty);
            row(
                entry,
                facts.get(&entry.name),
                last_live,
                section,
                at + 1,
                now,
            )
        })
        .map(|mut row| {
            row.home = home == Some(row.name.as_str());
            row
        })
        .collect();
    let home = home
        .filter(|home| rows.iter().any(|row| row.name == *home))
        .map(str::to_owned);
    Fleet { rows, home }
}

/// The orchestrator's own row, built as any session's row is but never listed:
/// its panel button wears its mark and its needs. `None` unless the proved
/// role `holder` is the canonical seat name and the world has it: a renamed
/// holder or a namesake without the role has no panel row.
#[must_use]
pub fn orchestrator(
    world: &World,
    holder: Option<&str>,
    facts: &BTreeMap<String, Facts>,
    needs: &BTreeMap<String, Section>,
    now: Timestamp,
) -> Option<Row> {
    let name = crate::orchestrator::ORCHESTRATOR_SESSION;
    if holder != Some(name) {
        return None;
    }
    let entry = world.sessions.iter().find(|entry| entry.name == name)?;
    let empty = Section::default();
    let section = needs.get(name).unwrap_or(&empty);
    Some(row(
        entry,
        facts.get(name),
        &BTreeMap::new(),
        section,
        0,
        now,
    ))
}

/// How one piece of a work step is inked: a mark in its accent, a count in the
/// text ink, a label or separator dim, and a wait-you count above zero in the
/// needs-you tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Mark(Mark),
    Text,
    Dim,
    Needs,
}

/// One work step as the pieces it is drawn in, each with its ink.
pub type Step = Vec<(String, Ink)>;

/// The text of `step`, its pieces joined.
#[must_use]
pub fn flat(step: &[(String, Ink)]) -> String {
    step.iter().map(|(text, _)| text.as_str()).collect()
}

/// The work of the whole fleet, as the orchestrator's panel header counts it:
/// what the fleet listing says of every running session on every server
/// `ae list` reads, the orchestrator included. The sidebar's own `Working`
/// counts the watchdog verdicts of this app's tmux server alone, so the two
/// can differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    /// Seats whose pane is not dead and whose declared state is `working`.
    pub working: usize,
    /// Seats whose pane is not dead and whose declared state is `waiting-user`.
    pub waiting: usize,
    /// Sessions the listing proves running.
    pub sessions: usize,
    /// A session's liveness is unknown or a source failed to list: the seat
    /// counts are lower bounds.
    pub partial: bool,
    /// The unread relay count or its proof failure.
    pub unread_relays: Option<crate::digest::UnreadRelayCount>,
}

impl Work {
    /// The counts of `world`. A stopped session counts nothing, and no seat
    /// of a session whose liveness is unknown does either.
    #[must_use]
    pub fn of(world: &World) -> Self {
        let mut work = Self {
            working: 0,
            waiting: 0,
            sessions: 0,
            partial: world.losses > 0,
            unread_relays: world.unread_relay_count(),
        };
        for entry in &world.sessions {
            match entry.status {
                Status::Running => work.sessions += 1,
                Status::Stopped => continue,
                Status::Unknown => {
                    work.partial = true;
                    continue;
                }
            }
            for agent in entry
                .agents
                .iter()
                .filter(|agent| agent.alive != Some(false))
            {
                match agent.state.as_deref() {
                    Some("working") => work.working += 1,
                    Some("waiting-user") => work.waiting += 1,
                    _ => {}
                }
            }
        }
        work
    }

    /// The header segment at each width it may take, longest first, as the
    /// sidebar band wears its counts: a mark and a count each,
    /// `fleet ● 7 working · ⚠ 2 wait you · ≡ 4 sessions`, the same without
    /// `fleet`, `● 7 · ⚠ 2 · ≡ 4` and `● 7 · ⚠ 2`. The marks are the band's
    /// (`*`, `!` and `=` with `icons` off). A `+` follows a seat count that is a
    /// lower bound, and `1 session` is the singular.
    #[must_use]
    pub fn steps(&self, icons: bool) -> [Step; 4] {
        let bound = if self.partial { "+" } else { "" };
        let noun = if self.sessions == 1 {
            "session"
        } else {
            "sessions"
        };
        let wait = if self.waiting > 0 {
            Ink::Needs
        } else {
            Ink::Text
        };
        let counts = [
            (
                Ink::Mark(Mark::Working),
                Mark::Working.glyph(icons),
                format!("{}{bound}", self.working),
                Ink::Text,
                " working",
            ),
            (
                Ink::Mark(Mark::NeedsYou),
                Mark::NeedsYou.glyph(icons),
                format!("{}{bound}", self.waiting),
                wait,
                " wait you",
            ),
            (
                Ink::Text,
                picker_glyph(icons),
                self.sessions.to_string(),
                Ink::Text,
                "",
            ),
        ];
        let build = |fleet: bool, words: bool, keep: usize| {
            let mut step: Step = Vec::new();
            if fleet {
                step.push(("fleet ".to_owned(), Ink::Dim));
            }
            for (at, (mark, glyph, count, ink, label)) in counts.iter().take(keep).enumerate() {
                if at > 0 {
                    step.push((" · ".to_owned(), Ink::Dim));
                }
                step.push(((*glyph).to_owned(), *mark));
                step.push((" ".to_owned(), Ink::Dim));
                step.push((count.clone(), *ink));
                if words {
                    let label = if at == 2 {
                        format!(" {noun}")
                    } else {
                        (*label).to_owned()
                    };
                    step.push((label, Ink::Dim));
                }
            }
            if let Some(count) = &self.unread_relays {
                let label = if words {
                    "relay replies unread"
                } else {
                    "relay unread"
                };
                if !step.is_empty() {
                    step.push((" · ".to_owned(), Ink::Dim));
                }
                step.push((format!("{label}: "), Ink::Dim));
                step.push((count.value(), Ink::Text));
            }
            step
        };
        [
            build(true, true, 3),
            build(false, true, 3),
            build(false, false, 3),
            build(
                false,
                false,
                if self.unread_relays.is_some() { 0 } else { 2 },
            ),
        ]
    }
}

/// One session's row.
fn row(
    entry: &SessionEntry,
    facts: Option<&Facts>,
    last_live: &BTreeMap<String, i64>,
    section: &Section,
    index: usize,
    now: Timestamp,
) -> Row {
    let stopped = entry.status == Status::Stopped;
    let agents = match facts {
        Some(Facts::Seats { agents, .. }) if !stopped => Some(agents.as_slice()),
        _ => None,
    };
    let mark = if stopped {
        Mark::Dead
    } else if entry.attention.is_some() {
        // Aggregated as MARKS: a stale seat's severity cannot hide another
        // seat that needs the human.
        Mark::for_reasons(
            entry
                .agents
                .iter()
                .filter_map(|agent| agent.reason)
                .chain(entry.attention),
        )
    } else {
        // The most actionable QUIET seat mark: a `waiting-agent` or `done`
        // seat must not draw as idle while the row's own tally counts it.
        // Dead, needs-you and stale belong to the world rollup
        // (`entry.attention`, the arm above), so a seat's own such mark is
        // ignored here.
        agents.map_or(Mark::Stale, |agents| {
            Mark::most_actionable(agents.iter().map(PickerAgent::mark).filter(|mark| {
                matches!(
                    mark,
                    Mark::Working | Mark::Background | Mark::WaitingAgent | Mark::Done | Mark::Idle
                )
            }))
        })
    };
    let counts = match (stopped, agents) {
        (true, _) => Counts::Stopped,
        (false, Some(agents)) => Counts::Marks(tally(agents)),
        (false, None) => Counts::Unknown,
    };
    let line2 = if stopped {
        Line2::NotRunning {
            seats: entry.agents.len(),
            stopped_secs: last_live
                .get(&entry.name)
                .map(|epoch| now.epoch().saturating_sub(*epoch).max(0)),
        }
    } else {
        line_two(entry, section, now)
    };
    Row {
        name: entry.name.clone(),
        index,
        mark,
        needy: section
            .rows
            .iter()
            .any(|row| matches!(row.verdict, Verdict::Reason(_))),
        unanswered: entry.unanswered,
        counts,
        line2,
        home: false,
    }
}

/// The seats' marks in urgency order, a blocked seat apart from the rest of
/// its mark, non-zero only.
pub(super) fn tally(agents: &[PickerAgent]) -> Vec<(Mark, bool, usize)> {
    Mark::BY_URGENCY
        .into_iter()
        .flat_map(|mark| [(mark, false), (mark, true)])
        .filter_map(|(mark, blocked)| {
            let count = agents
                .iter()
                .filter(|agent| agent.mark() == mark && (agent.state == "blocked") == blocked)
                .count();
            (count > 0).then_some((mark, blocked, count))
        })
        .collect()
}

/// A running session's line 2: the open question, else a seat down, else the
/// goal, else nothing to say.
fn line_two(entry: &SessionEntry, section: &Section, now: Timestamp) -> Line2 {
    let reasons = || {
        section.rows.iter().filter_map(|row| match row.verdict {
            Verdict::Reason(reason) => Some((row, reason)),
            Verdict::Unknown(_) => None,
        })
    };
    if let Some((row, reason)) = reasons().find(|(_, reason)| *reason != Reason::Dead) {
        return Line2::Question {
            text: asked(&row.detail, reason),
            age_secs: micros_age(row.since_micros, now),
        };
    }
    if reasons().any(|(_, reason)| reason == Reason::Dead) {
        return Line2::SeatDown;
    }
    match entry.goal.as_deref().filter(|goal| !goal.trim().is_empty()) {
        Some(goal) => Line2::Goal {
            text: goal.to_owned(),
            age_secs: entry
                .goal_set_epoch
                .map(|epoch| now.epoch().saturating_sub(epoch).max(0)),
        },
        None => Line2::NoGoal,
    }
}

/// What a needs row asks: its record's words, or the reason's own word when
/// the record says nothing.
pub(crate) fn asked(detail: &str, reason: Reason) -> String {
    if detail.trim().is_empty() {
        reason.as_str().to_owned()
    } else {
        detail.to_owned()
    }
}

/// Seconds from an epoch-micros stamp to `now`, never negative.
pub(crate) fn micros_age(micros: Option<i64>, now: Timestamp) -> Option<i64> {
    micros.map(|micros| now.epoch().saturating_sub(micros / 1_000_000).max(0))
}

/// The whole fleet in numbers for the header; `agents` are the live seats of the
/// running sessions, a stopped session's saved seats and a dead seat not among
/// them. `working` and `background` count their respective marks. A running
/// session without seat facts makes all three seat counts lower bounds.
#[derive(Debug, Default)]
pub(crate) struct Summary {
    pub agents: usize,
    pub working: usize,
    pub background: usize,
    pub needy: usize,
    pub unknown: bool,
}

/// The fleet's [`Summary`], counted from each row's seat counts, never its mark.
pub(crate) fn summary(fleet: &Fleet) -> Summary {
    let mut sum = Summary::default();
    for row in &fleet.rows {
        sum.needy += usize::from(row.needy);
        match &row.counts {
            Counts::Marks(marks) => marks
                .iter()
                .filter(|(mark, _, _)| *mark != Mark::Dead)
                .for_each(|(mark, _, count)| {
                    sum.agents = sum.agents.saturating_add(*count);
                    match mark {
                        Mark::Working => sum.working = sum.working.saturating_add(*count),
                        Mark::Background => {
                            sum.background = sum.background.saturating_add(*count);
                        }
                        _ => {}
                    }
                }),
            Counts::Unknown => sum.unknown = true,
            Counts::Stopped => {}
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    //! Mutation pins (pins-plan.md #63/#71/#73). Oracles: the `app_spec` model
    //! rule (a home with no row is no home) and the attention-line contract
    //! (plain-word location only after a needy row scrolled out of view).

    use std::collections::BTreeMap;

    use super::{Counts, Facts, Fleet, Ink, Line2, Row, Work, rows};
    use crate::digest::{SessionEntry, Status};
    use crate::listing::World;
    use crate::theme::{FleetOrder, Mark};
    use crate::time::Timestamp;
    use crate::tmux::PickerAgent;

    fn plain(work: &Work, icons: bool) -> Vec<String> {
        work.steps(icons)
            .iter()
            .map(|step| super::flat(step))
            .collect()
    }

    #[test]
    fn the_work_steps_wear_the_icons_the_sidebar_band_wears() {
        let work = Work {
            working: 1,
            waiting: 4,
            sessions: 13,
            partial: false,
            unread_relays: None,
        };
        assert_eq!(
            plain(&work, true),
            [
                "fleet ● 1 working · ⚠ 4 wait you · ≡ 13 sessions",
                "● 1 working · ⚠ 4 wait you · ≡ 13 sessions",
                "● 1 · ⚠ 4 · ≡ 13",
                "● 1 · ⚠ 4",
            ]
        );
        assert_eq!(
            plain(&work, false),
            [
                "fleet * 1 working · ! 4 wait you · = 13 sessions",
                "* 1 working · ! 4 wait you · = 13 sessions",
                "* 1 · ! 4 · = 13",
                "* 1 · ! 4",
            ]
        );
    }

    #[test]
    fn rw_work_header_keeps_unknown_relay_evidence_at_every_step() {
        let work = Work {
            working: 1,
            waiting: 2,
            sessions: 3,
            partial: false,
            unread_relays: Some(crate::digest::UnreadRelayCount::Unknown(
                "own journal incomplete".to_owned(),
            )),
        };
        let steps = plain(&work, false);
        assert!(steps[0].contains("relay replies unread: unknown (own journal incomplete)"));
        assert_eq!(steps[3], "relay unread: unknown (own journal incomplete)");
    }

    #[test]
    fn rw_work_header_keeps_the_unread_relay_count_at_every_width() {
        let work = Work {
            working: 1,
            waiting: 2,
            sessions: 3,
            partial: false,
            unread_relays: Some(crate::digest::UnreadRelayCount::Known {
                count: 4,
                incomplete: true,
            }),
        };
        let steps = plain(&work, false);
        assert!(steps[0].contains("relay replies unread: 4+?"));
        assert_eq!(steps[3], "relay unread: 4+?");
    }

    #[test]
    fn a_lower_bound_keeps_its_plus_and_one_session_stays_singular() {
        let work = Work {
            working: 5,
            waiting: 2,
            sessions: 1,
            partial: true,
            unread_relays: None,
        };
        assert_eq!(
            plain(&work, true),
            [
                "fleet ● 5+ working · ⚠ 2+ wait you · ≡ 1 session",
                "● 5+ working · ⚠ 2+ wait you · ≡ 1 session",
                "● 5+ · ⚠ 2+ · ≡ 1",
                "● 5+ · ⚠ 2+",
            ]
        );
    }

    #[test]
    fn every_glyph_is_one_cell_and_the_inks_follow_the_band() {
        let work = Work {
            working: 0,
            waiting: 3,
            sessions: 2,
            partial: false,
            unread_relays: None,
        };
        for icons in [true, false] {
            for step in work.steps(icons) {
                for (text, _) in &step {
                    assert!(!text.is_empty());
                }
                let glyphs: Vec<_> = step
                    .iter()
                    .filter(|(_, ink)| matches!(ink, Ink::Mark(_)))
                    .collect();
                assert!(glyphs.iter().all(|(text, _)| text.chars().count() == 1));
            }
        }
        let step = &work.steps(true)[0];
        let ink_of = |needle: &str| {
            step.iter()
                .find(|(text, _)| text == needle)
                .map(|(_, ink)| *ink)
        };
        assert_eq!(ink_of("●"), Some(Ink::Mark(Mark::Working)));
        assert_eq!(ink_of("⚠"), Some(Ink::Mark(Mark::NeedsYou)));
        assert_eq!(ink_of("≡"), Some(Ink::Text));
        assert_eq!(ink_of("0"), Some(Ink::Text));
        assert_eq!(ink_of("3"), Some(Ink::Needs));
        assert_eq!(ink_of("2"), Some(Ink::Text));
        assert_eq!(ink_of(" working"), Some(Ink::Dim));
        assert_eq!(ink_of(" · "), Some(Ink::Dim));
        let calm = Work { waiting: 0, ..work };
        let step = &calm.steps(true)[1];
        let wait = step.iter().find(|(_, ink)| *ink == Ink::Needs);
        assert!(wait.is_none(), "a zero wait-you count wears the text ink");
    }

    fn fleet_of(names: &[&str], home: &str) -> Fleet {
        let now = Timestamp::from_epoch(1_759_500_600);
        let sessions = names
            .iter()
            .map(|name| SessionEntry::new(*name, Status::Running))
            .collect();
        rows(
            &World::new(now, sessions),
            None,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &FleetOrder::EMPTY,
            &BTreeMap::new(),
            Some(home),
            now,
        )
    }

    /// Reordering by a name list: listed rows in its order, unlisted after in
    /// their own, every `index` renumbered.
    #[test]
    fn arranging_follows_the_names_and_renumbers() {
        let row = |name: &str, index| Row {
            name: name.to_owned(),
            index,
            mark: Mark::Idle,
            needy: false,
            unanswered: None,
            counts: Counts::Unknown,
            line2: Line2::NoGoal,
            home: false,
        };
        let fleet = Fleet {
            rows: vec![row("a", 1), row("b", 2), row("c", 3), row("d", 4)],
            home: None,
        };
        let arranged = fleet.arranged(&["c".to_owned(), "a".to_owned()]);
        let seen: Vec<(&str, usize)> = arranged
            .rows
            .iter()
            .map(|row| (row.name.as_str(), row.index))
            .collect();
        assert_eq!(seen, [("c", 1), ("a", 2), ("b", 3), ("d", 4)]);
    }

    /// Oracle: the ask (#237 item 7) and `Mark::BY_URGENCY` - with no
    /// attention a session shows its most actionable QUIET seat, so a
    /// `waiting-agent` or `done` seat does not draw as idle while the same
    /// row tallies it; a seat's own attention-class mark adds nothing (the
    /// world rollup owns those). Both seat orders.
    #[test]
    fn a_session_with_no_attention_shows_its_most_actionable_seat_in_either_order() {
        let now = Timestamp::from_epoch(1_759_500_600);
        let seat = |name: &str, state: &str| PickerAgent {
            name: name.to_owned(),
            profile: "p".to_owned(),
            state: state.to_owned(),
            pane: "%1".to_owned(),
            client: String::new(),
            model: String::new(),
            effort: String::new(),
            drift: false,
            task: false,
        };
        let session_mark = |states: [&str; 2]| {
            let agents = vec![seat("lead", states[0]), seat("colead", states[1])];
            let facts = BTreeMap::from([(
                "s".to_owned(),
                Facts::Seats {
                    id: "$1".to_owned(),
                    agents,
                },
            )]);
            let world = World::new(now, vec![SessionEntry::new("s", Status::Running)]);
            let fleet = rows(
                &world,
                None,
                &facts,
                &BTreeMap::new(),
                &FleetOrder::EMPTY,
                &BTreeMap::new(),
                None,
                now,
            );
            fleet.rows[0].mark
        };
        let cases = [
            (["done", "idle"], Mark::Done),
            (["waiting-agent", "idle"], Mark::WaitingAgent),
            (["waiting-agent", "done"], Mark::WaitingAgent),
            (["working", "waiting-agent"], Mark::Working),
            (["working", "done"], Mark::Working),
            (["idle", "idle"], Mark::Idle),
            // A seat's own attention-class mark is the world rollup's to
            // show (`entry.attention`); with none, it adds nothing here.
            (["blocked", "done"], Mark::Done),
            (["dead", "waiting-agent"], Mark::WaitingAgent),
            (["blocked", "working"], Mark::Working),
            (["stale", "idle"], Mark::Idle),
        ];
        for ([first, second], expected) in cases {
            assert_eq!(session_mark([first, second]), expected, "{first}, {second}");
            assert_eq!(session_mark([second, first]), expected, "{second}, {first}");
        }
    }

    #[test]
    fn home_is_kept_only_when_its_session_has_a_row() {
        assert_eq!(fleet_of(&["api"], "api").home.as_deref(), Some("api"));
        assert_eq!(fleet_of(&["web"], "api").home, None);
    }
}
