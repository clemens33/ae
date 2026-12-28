//! The watchdog's dialog-stuck pass: a seat whose screen no frame grammar and
//! no recognized-dialog reader can read.
//!
//! Every session's own watchdog samples its own seats ([`Cycle::dialog_seat`])
//! and keeps the episode in its own journal ([`crate::dialog`]): it opens
//! after three consecutive unknown readings of one start of a Claude seat,
//! on a dispatched or automatic reseat refused for that unknown frame, past
//! the seat's declared bound, or on the first reading when the orchestrator's
//! own queued self-reseat is held on it. Where the checked screen of a Claude
//! seat proves its live composer drawn or clipped, busy or not, the streak and
//! the bound never open, and only a refusal does. A known frame of the same
//! start closes it (`recovered`), as that proof closes a streak or bound
//! episode; another start closes it too (`boundary`).
//!
//! The notice is one per episode. An ordinary seat's episode reaches the
//! orchestrator through its change pulse. The orchestrator seat itself cannot
//! hear its own: its own watchdog writes one targetless owner row
//! ([`Cycle::dialog_owner`]), which the bridges mirror, and every other
//! session's watchdog tells its own lead pair once ([`Cycle::dialog_leads`],
//! the blocknotice model). The seat proof is [`crate::meta::is_seat`]; the
//! role census the shell wires in says whether one seat is proved. No key is
//! ever sent to the stuck pane.

use super::blocknotice::can_hear;
use super::self_reseat::Hold;
use super::{Cycle, SeatVerdict};
use crate::dialog::{self, Episode, HeldProof, Reading, Sample, Start, Step};
use crate::events::{Event, SessionKey};
use crate::harness_state::HarnessState;
use crate::telegram::bridge::Census;
use crate::time::Timestamp;
use crate::tracked::{self, EventFields};
use crate::watchdog::MAIN_SLOT;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Whether the cycle's self-reseat hold arms the early dialog trigger: the
/// typed unknown-frame hold, and no human draft. `book_typed` judges the frame
/// before the draft, so the draft is checked here on its own.
pub(super) fn held_unknown(hold: Option<Hold>, human_draft: bool) -> bool {
    hold == Some(Hold::FrameUnknown) && !human_draft
}

/// One seat's run of consecutive unknown readings: its slot, the one start
/// they all read, and how many.
pub(super) type Streak = (String, Start, u32);

/// What the daemon carries for this pass between cycles.
pub(super) struct Memo {
    /// Consecutive unknown readings by slot, each of one start. A seat this
    /// cycle did not sample loses its streak.
    pub(super) streaks: Vec<Streak>,
    /// The orchestrator role census the shell wired in.
    pub(super) census: Census,
}

impl Default for Memo {
    fn default() -> Self {
        Self {
            streaks: Vec::new(),
            census: unwired,
        }
    }
}

/// The census of a daemon nobody wired one into: it proves nothing.
pub(super) fn unwired(_root: &Path) -> Result<Option<String>, String> {
    Err("the orchestrator role census is not wired".to_owned())
}

/// One seat's reading of this cycle, as the cycle loop holds it.
pub(super) struct Sight<'a> {
    pub(super) slot: &'a str,
    pub(super) agent: &'a str,
    pub(super) pane: &'a str,
    pub(super) tool: crate::tool::ToolKind,
    pub(super) bin: &'a str,
    pub(super) events: &'a [Event],
    pub(super) key: SessionKey<'a>,
    /// The cycle's own capture, when it was taken and valid UTF-8.
    pub(super) capture: Option<&'a str>,
    /// The cycle's effective frame for that capture.
    pub(super) frame: HarnessState,
    /// The cycle's proven tool start (`<slot>:<launch>:<pid>`).
    pub(super) start: Option<&'a str>,
    pub(super) release: &'a crate::harness_state::Release,
    /// [`held_unknown`] of this cycle's self-reseat hold.
    pub(super) held: bool,
}

/// The orchestrator seat whose episodes route to the owner and the leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    /// The session's current name: its directory's name.
    pub(super) name: String,
    /// The session's current uuid.
    pub(super) uuid: String,
    /// The session directory.
    pub(super) dir: PathBuf,
    /// Why the census could not prove this one seat, when it could not.
    pub(super) unproved: Option<String>,
}

/// The self-route source the session at `dir` is: its canonical directory
/// under `root`, its meta proves [`crate::meta::is_seat`] and names a usable
/// uuid. The census proves it when it names this very session; an error, or
/// another holder while this meta still proves the seat, leaves it unproved.
/// Anything else is no source: its episode takes the ordinary pulse route.
pub(super) fn self_source(root: &Path, dir: &Path, census: Census) -> Option<Source> {
    let name = dir.file_name()?.to_str()?;
    if !crate::config::is_session_name(name) {
        return None;
    }
    if dir != crate::lifecycle::sessions_dir(root).join(name) {
        return None;
    }
    let bytes = crate::meta::read_bytes(dir).ok()?;
    if !crate::meta::is_seat(&bytes, root) {
        return None;
    }
    let uuid = crate::meta::session_id_in(dir);
    SessionKey::new(name, &uuid).id?;
    let unproved = match census(root) {
        Ok(Some(holder)) if holder == name => None,
        Ok(Some(holder)) => Some(format!("the census names {holder}")),
        Ok(None) => Some("the census names no holder".to_owned()),
        Err(why) => Some(why),
    };
    Some(Source {
        name: name.to_owned(),
        uuid,
        dir: dir.to_path_buf(),
        unproved,
    })
}

/// The candidate source directories under `root`: the one the census names,
/// or on a failed census every canonical session directory whose meta proves
/// the seat. Each still passes [`self_source`].
fn source_dirs(root: &Path, census: Census) -> Vec<PathBuf> {
    let sessions = crate::lifecycle::sessions_dir(root);
    match census(root) {
        Ok(Some(name)) => vec![sessions.join(name)],
        Ok(None) => Vec::new(),
        Err(_) => crate::lifecycle::census(root)
            .ok()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|name| sessions.join(name))
            .filter(|dir| {
                crate::meta::read_bytes(dir).is_ok_and(|bytes| crate::meta::is_seat(&bytes, root))
            })
            .collect(),
    }
}

/// A journal read that proves what it holds: `None` when it cannot be read
/// or classified, so nothing then proves an episode closed or a receipt
/// missing.
pub(super) fn journal(dir: &Path) -> Option<Vec<Event>> {
    match crate::store::open(dir).events_source() {
        crate::store::SourceRead::Absent => Some(Vec::new()),
        crate::store::SourceRead::Ready(bytes) => Some(
            crate::event_text::read_lines(&bytes)
                .into_iter()
                .filter_map(|line| Event::parse_line(&String::from_utf8_lossy(line)).ok())
                .collect(),
        ),
        crate::store::SourceRead::Invalid(_) | crate::store::SourceRead::Unreadable(_) => None,
    }
}

/// The source's open main-seat episode, read again from its journal.
fn source_episode(source: &Source) -> Option<Episode> {
    let events = journal(&source.dir)?;
    dialog::open_episode(
        &events,
        SessionKey::new(&source.name, &source.uuid),
        MAIN_SLOT,
    )
}

/// The process start identity of the start token's pid.
fn start_of(token: &str) -> Option<Start> {
    let pid = token.rsplit_once(':')?.1.parse::<u32>().ok()?;
    Some(Start {
        start: token.to_owned(),
        start_at: crate::deliver::receipt::identity_of(pid)?,
    })
}

/// Whether the tool's unknown readings count toward the streak: the adapter
/// table's [`crate::tool::ToolKind::unknown_streak_counts`], Claude only.
fn modelled(tool: crate::tool::ToolKind) -> bool {
    tool.unknown_streak_counts()
}

/// Whether the checked plain `screen` draws a Claude seat's live composer:
/// the delivery grammar's drawn-composer proof, or its clipped proof of a box
/// that a long draft scrolls. Claude only: a selected Codex dialog row reads
/// as Codex's composer, and the plain capture cannot prove Codex's style.
fn claude_composer_drawn(tool: crate::tool::ToolKind, screen: &str) -> bool {
    let input = tool.adapter().input;
    tool.plain_composer_proved()
        && (crate::deliver::region::composer_drawn(screen, input.model, input.composed)
            || crate::deliver::region::clipped(&crate::deliver::region::parse(screen)))
}

/// The streak count of this cycle's unknown reading of `start` in `slot`: one
/// more than the prior cycle's run of that very slot and start, else one.
fn carried(prior: &[Streak], slot: &str, start: &Start) -> u32 {
    prior
        .iter()
        .find(|(held_slot, held, _)| held_slot == slot && held == start)
        .map_or(1, |(_, _, count)| count.saturating_add(1))
}

/// Whether this cycle's step may take the early open of the seat's own held
/// self-reseat: only a step that would hold, of a seat held on its unknown
/// frame.
fn early_due(step: &Step, held: bool) -> bool {
    *step == Step::Hold && held
}

/// Whether the lead-pair seat in `slot` is due the notice of `episode` on
/// this cycle: it can hear it and the snapshot holds no receipt for it. The
/// send rechecks the receipt under the notice lock.
fn lead_due(
    verdicts: &[(String, SeatVerdict)],
    snapshot: &[Event],
    episode: &str,
    slot: &str,
) -> bool {
    can_hear(verdicts, slot) && !dialog::lead_told(snapshot, episode, slot)
}

/// A minted episode id: `dg-<now>-<8 hex>`.
fn mint(now: Timestamp) -> String {
    use std::hash::{BuildHasher, RandomState};
    let entropy = RandomState::new().hash_one((std::process::id(), now.epoch()));
    tracked::request_id(dialog::EPISODE_PREFIX, now, entropy)
}

impl Cycle<'_> {
    /// Sample one seat, carry its streak, and open or close its episode.
    /// A seat whose cycle capture reads known and that has no open episode
    /// costs nothing more; any other takes one checked screen capture and one
    /// start-time read.
    pub(super) fn dialog_seat(
        &self,
        sight: &Sight<'_>,
        (prior, next): (&[Streak], &mut Vec<Streak>),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let history = dialog::reading(sight.capture, sight.frame, sight.bin);
        let open = dialog::open_episode(sight.events, sight.key, sight.slot);
        if history != Reading::Unknown && open.is_none() {
            return Ok(());
        }
        let start = sight.start.and_then(start_of);
        let checked = crate::transport::capture_screen_checked(self.server, sight.pane);
        let screen = match &checked {
            Some((text, true)) => {
                let frame = crate::harness_state::classify_seat(text, sight.tool, sight.release);
                (dialog::reading(Some(text), frame, sight.bin), text.as_str())
            }
            _ => (Reading::Failed, ""),
        };
        // The proof reads the text already checked: no extra capture, and only
        // for a screen that reads unknown.
        let drawn = screen.0 == Reading::Unknown && claude_composer_drawn(sight.tool, screen.1);
        let sample = dialog::sample_of(history, screen, start, drawn);
        // A drawn composer counts nothing, so it ends the seat's streak.
        let streak = match &sample {
            Sample::Unknown { start, .. } => {
                let count = carried(prior, sight.slot, start);
                next.push((sight.slot.to_owned(), start.clone(), count));
                count
            }
            Sample::Missing | Sample::Known(_) | Sample::Drawn { .. } => 0,
        };
        let mut step = dialog::step(
            sight.events,
            sight.key,
            sight.slot,
            sight.agent,
            &sample,
            streak,
            modelled(sight.tool),
        );
        if early_due(&step, sight.held) {
            let proof = self.held_request(sight.agent);
            if let Some(cause) =
                dialog::held_open(sight.events, sight.key, sight.slot, &sample, proof.as_ref())
            {
                step = Step::Open(cause);
            }
        }
        match (step, &sample) {
            (
                Step::Open(cause),
                Sample::Unknown { start, frame } | Sample::Drawn { start, frame },
            ) => {
                let profile = dialog::Profile::of(
                    self.roster
                        .iter()
                        .find(|entry| entry.slot == sight.slot)
                        .and_then(|entry| entry.profile.as_deref()),
                );
                let now = Timestamp::now();
                let summary = dialog::open_summary(cause, start, frame, &profile);
                self.dialog_row(
                    now,
                    dialog::OPEN_ACTION,
                    (sight.agent, sight.slot, sight.pane),
                    &mint(now),
                    &summary,
                    err,
                )
            }
            (Step::Close { id, why }, _) => self.dialog_row(
                Timestamp::now(),
                dialog::CLEARED_ACTION,
                (sight.agent, sight.slot, sight.pane),
                &id,
                &format!("why={why}"),
                err,
            ),
            _ => Ok(()),
        }
    }

    /// The proof that this session's own queued self-reseat is current: a
    /// ready request, not claimed, not expired, of this session's uuid, the
    /// main seat, its agent and its current launch. Read-only.
    fn held_request(&self, agent: &str) -> Option<HeldProof> {
        use crate::reseat::request;
        let request::Found::Ready(found) = request::read(self.meta_dir, request::FILE) else {
            return None;
        };
        let claimed = !matches!(
            request::read(self.meta_dir, request::CLAIMED),
            request::Found::Absent
        );
        let crate::tracked::LaunchRow::Token(launch) = self.launch_row(MAIN_SLOT) else {
            return None;
        };
        let current = !claimed
            && !found.expired(Timestamp::now())
            && found.uuid == crate::meta::session_id_in(self.meta_dir)
            && found.slot == MAIN_SLOT
            && found.agent == agent
            && found.launch == launch;
        current.then_some(HeldProof {
            launch: found.launch,
        })
    }

    /// Append one dialog row to this session's own journal, with the complete
    /// target route of the seat `(agent, slot, pane)`. A session with no
    /// usable uuid writes nothing: the next cycle tries again.
    fn dialog_row(
        &self,
        ts: Timestamp,
        action: &str,
        (agent, slot, pane): (&str, &str, &str),
        reference: &str,
        summary: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let session_id = crate::meta::session_id_in(self.meta_dir);
        let Some(id) = SessionKey::new(self.session, &session_id).id else {
            writeln!(
                err,
                "ae: watchdog: {action} for {agent} not recorded: the session has no usable id"
            )?;
            return Ok(());
        };
        let line = tracked::event_line(&EventFields {
            ts,
            actor: super::ACTOR,
            action,
            target: agent,
            reference,
            actor_slot: "",
            actor_session: self.session,
            target_slot: slot,
            target_session: self.session,
            actor_session_id: "",
            target_session_id: id,
            target_server: "",
            target_pane: pane,
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary,
            body_file: "",
        });
        if let Err(why) = crate::store::open(self.meta_dir).append_event(&line) {
            writeln!(
                err,
                "ae: watchdog: {action} for {agent} not recorded: {why}"
            )?;
        }
        Ok(())
    }

    /// The state root this session lives under.
    fn root(&self) -> Option<&Path> {
        self.meta_dir.parent().and_then(Path::parent)
    }

    /// R1: when this session is the orchestrator seat and its main seat's
    /// episode stands, append one targetless owner row for it, under the
    /// notice lock after a journal reread. The append is the delivery and the
    /// receipt; a new episode is told again, a close tells nothing.
    pub(super) fn dialog_owner(
        &self,
        census: Census,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if !self.meta_agent {
            return Ok(());
        }
        let Some(source) = self
            .root()
            .and_then(|root| self_source(root, self.meta_dir, census))
        else {
            return Ok(());
        };
        let lock = crate::store::lock_path(&self.meta_dir.join(dialog::NOTICE_ACTION));
        let Ok(_held) = crate::store::lock(&lock, crate::store::LOCK_WAIT) else {
            return Ok(());
        };
        let Some(events) = journal(self.meta_dir) else {
            return Ok(());
        };
        let key = SessionKey::new(&source.name, &source.uuid);
        let Some(episode) = dialog::open_episode(&events, key, MAIN_SLOT) else {
            return Ok(());
        };
        if dialog::owner_told(&events, &episode.id) {
            return Ok(());
        }
        let line = tracked::chat_line_for(
            Timestamp::now(),
            super::ACTOR,
            "",
            &episode.id,
            &dialog::owner_text(&source.name, &episode),
        );
        if let Err(why) = crate::store::open(self.meta_dir).append_event(&line) {
            writeln!(err, "ae: watchdog: dialog owner notice not recorded: {why}")?;
        }
        Ok(())
    }

    /// R2: tell each lead-pair seat of this session, once per episode, about
    /// the orchestrator seat of another session whose main seat's episode
    /// stands. A seat that is dead or on a human prompt waits for a later
    /// cycle; only a delivered, or possibly delivered, notice leaves a
    /// receipt. A session with no usable uuid could not record that receipt,
    /// so it tells nothing.
    pub(super) fn dialog_leads(
        &self,
        census: Census,
        (verdicts, observed): (&[(String, SeatVerdict)], &[crate::tmux::WatchPane]),
        snapshot: &[Event],
    ) {
        let own = crate::meta::session_id_in(self.meta_dir);
        let (Some(root), Some(_)) = (self.root(), SessionKey::new(self.session, &own).id) else {
            return;
        };
        for dir in source_dirs(root, census) {
            if dir.file_name() == self.meta_dir.file_name() {
                continue;
            }
            let Some(source) = self_source(root, &dir, census) else {
                continue;
            };
            let Some(episode) = source_episode(&source) else {
                continue;
            };
            for entry in self
                .roster
                .iter()
                .filter(|entry| super::in_lead_pair(&entry.slot, self.lead_pair))
            {
                if lead_due(verdicts, snapshot, &episode.id, &entry.slot) {
                    self.claim_and_tell_dialog((entry, observed), root, &source, census);
                }
            }
        }
    }

    /// One lead notice under this session's notice lock, after reading the
    /// own journal, the source proof and the source episode again.
    fn claim_and_tell_dialog(
        &self,
        (entry, observed): (&crate::meta::RosterEntry, &[crate::tmux::WatchPane]),
        root: &Path,
        source: &Source,
        census: Census,
    ) {
        let lock = crate::store::lock_path(&self.meta_dir.join(dialog::NOTICE_ACTION));
        let Ok(_held) = crate::store::lock(&lock, crate::store::LOCK_WAIT) else {
            return;
        };
        let Some(events) = journal(self.meta_dir) else {
            return;
        };
        let Some(source) = self_source(root, &source.dir, census) else {
            return;
        };
        let Some(episode) = source_episode(&source) else {
            return;
        };
        if dialog::lead_told(&events, &episode.id, &entry.slot) {
            return;
        }
        let reference = dialog::notice_ref(&episode.id, &entry.slot);
        let text = dialog::lead_text(&source.name, &episode, source.unproved.as_deref());
        let Some((request, launch)) = self.lead_notice_request(
            (entry, observed),
            (dialog::NOTICE_ACTION, &reference, &text),
        ) else {
            return;
        };
        let mut err = std::io::stderr();
        let Ok(Some(guard)) = crate::tracked::admit_leg(&request, (&entry.slot, launch), &mut err)
        else {
            return;
        };
        let Ok(_delivery) = self.hold_delivery(&entry.name) else {
            return;
        };
        let landed = matches!(
            crate::deliver::deliver_checked(&request, Some(&guard), false, &mut err),
            Ok(Ok(_) | Err(crate::deliver::Failure::Unconfirmed { notice: false, .. }))
        );
        if landed {
            let _ = self.dialog_row(
                Timestamp::now(),
                dialog::NOTICE_ACTION,
                (&entry.name, &entry.slot, request.pane),
                &reference,
                &dialog::notice_summary(&source.uuid, &source.name, &episode.agent),
                &mut err,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "a fixture names its own setup")]

    use super::{
        Event, SeatVerdict, Start, Step, Streak, carried, early_due, lead_due, modelled,
        self_source, source_dirs, unwired,
    };
    use crate::dialog::{self, Cause};
    use crate::telegram::bridge::Census;
    use crate::tool::ToolKind;
    use std::fs;
    use std::path::PathBuf;

    const UUID: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";

    /// A state root with the orchestrator seat `orch` and a plain session
    /// `plain`, each with its meta.
    fn root(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("ae-dialogwatch-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sessions = crate::lifecycle::sessions_dir(&root);
        let seat = format!(
            "schema=2\nsession_id={UUID}\nmeta_agent=true\nlocal_config={}\n",
            root.join(crate::meta::SEAT_CONFIG_FILE).display()
        );
        for (name, meta) in [("orch", seat.as_str()), ("plain", "schema=2\n")] {
            fs::create_dir_all(sessions.join(name)).expect("SETUP: a session dir");
            fs::write(sessions.join(name).join("meta"), meta).expect("SETUP: a meta");
        }
        root
    }

    /// An unwired census proves nothing, so the lead route falls back to
    /// every canonical session whose meta proves the seat.
    #[test]
    fn an_unwired_census_proves_nothing_and_falls_back_to_the_meta_scan() {
        let root = root("unwired");
        assert!(unwired(&root).is_err());
        let sessions = crate::lifecycle::sessions_dir(&root);
        assert_eq!(source_dirs(&root, unwired), [sessions.join("orch")]);
        let _ = fs::remove_dir_all(&root);
    }

    /// The census proves the seat only when it names this very session; any
    /// other answer leaves the source standing but unproved, with its reason.
    #[test]
    fn only_a_census_naming_this_session_proves_its_seat() {
        let root = root("source");
        let dir = crate::lifecycle::sessions_dir(&root).join("orch");
        let names_orch: Census = |_| Ok(Some("orch".to_owned()));
        let names_other: Census = |_| Ok(Some("other".to_owned()));
        let names_nobody: Census = |_| Ok(None);
        let fails: Census = |_| Err("no census".to_owned());
        let unproved = |census: Census| {
            self_source(&root, &dir, census)
                .expect("the seat meta makes a source")
                .unproved
        };
        assert_eq!(unproved(names_orch), None);
        assert_eq!(
            unproved(names_other).as_deref(),
            Some("the census names other")
        );
        assert_eq!(
            unproved(names_nobody).as_deref(),
            Some("the census names no holder")
        );
        assert_eq!(unproved(fails).as_deref(), Some("no census"));
        let plain = crate::lifecycle::sessions_dir(&root).join("plain");
        assert_eq!(self_source(&root, &plain, names_orch), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// The Codex composer can read unknown while it holds a healthy draft.
    /// Only Claude counts unknown readings toward the streak in this slice.
    #[test]
    fn only_claude_counts_unknown_readings() {
        for (tool, counts) in [
            (ToolKind::Claude, true),
            (ToolKind::Codex, false),
            (ToolKind::Gemini, false),
            (ToolKind::Agy, false),
            (ToolKind::Grok, false),
            (ToolKind::Muse, false),
            (ToolKind::OpenCode, false),
            (ToolKind::Unknown, false),
        ] {
            assert_eq!(modelled(tool), counts, "{tool:?}");
        }
    }

    /// The border belongs to the Claude adapter. A clipped draft can
    /// prove occupancy even when its prompt has scrolled out of view.
    #[test]
    fn only_claude_accepts_plain_composer_evidence() {
        let idle =
            include_str!("../../../tests/fixtures/dialoganswer-false-stuck/idle-no-status.txt");
        let draft = crate::sgr::plain_text(include_str!(
            "../../../tests/fixtures/harness-state/claude-scrolled-above-2.1.337-80x24.esc"
        ));
        for (frame, screen) in [("idle", idle), ("clipped", draft.as_str())] {
            for tool in [
                ToolKind::Claude,
                ToolKind::Codex,
                ToolKind::Gemini,
                ToolKind::Agy,
                ToolKind::Grok,
                ToolKind::Muse,
                ToolKind::OpenCode,
                ToolKind::Unknown,
            ] {
                assert_eq!(
                    super::claude_composer_drawn(tool, screen),
                    tool == ToolKind::Claude,
                    "{tool:?} on {frame}"
                );
            }
        }
    }

    fn start(token: &str) -> Start {
        Start {
            start: token.to_owned(),
            start_at: "TueDec220600002026".to_owned(),
        }
    }

    /// A streak carries only for the very slot and start it counted.
    #[test]
    fn a_streak_carries_only_for_its_own_slot_and_start() {
        let prior: Vec<Streak> = vec![
            ("main".to_owned(), start("main:L:1"), 2),
            ("spawned.1".to_owned(), start("spawned.1:L:2"), 5),
        ];
        assert_eq!(carried(&prior, "main", &start("main:L:1")), 3);
        assert_eq!(carried(&prior, "main", &start("main:L:9")), 1);
        assert_eq!(carried(&prior, "spawned.2", &start("main:L:1")), 1);
        assert_eq!(carried(&[], "main", &start("main:L:1")), 1);
        let full: Vec<Streak> = vec![("main".to_owned(), start("main:L:1"), u32::MAX)];
        assert_eq!(carried(&full, "main", &start("main:L:1")), u32::MAX);
    }

    /// The early open applies only to a step that would hold, of a seat held
    /// on its unknown frame.
    #[test]
    fn only_a_holding_step_of_a_held_seat_takes_the_early_open() {
        let close = Step::Close {
            id: "dg-20261223T060000Z-0123abcd".to_owned(),
            why: "boundary",
        };
        assert!(early_due(&Step::Hold, true));
        for (step, held) in [
            (Step::Hold, false),
            (Step::Open(Cause::Unknown3), true),
            (Step::Open(Cause::Unknown3), false),
            (close.clone(), true),
            (close, false),
        ] {
            assert!(!early_due(&step, held), "{step:?} held={held}");
        }
    }

    fn seat(verdict: super::super::Verdict) -> SeatVerdict {
        SeatVerdict {
            verdict,
            frame: crate::harness_state::HarnessState::default(),
            task: false,
        }
    }

    /// A lead is due the notice only while it can hear and holds no receipt.
    #[test]
    fn a_lead_is_due_only_while_it_hears_and_holds_no_receipt() {
        use super::super::Verdict::{Dead, HumanPrompt, Idle};
        const EPISODE: &str = "dg-20261223T060000Z-0123abcd";
        let receipt = Event::parse_line(&format!(
            r#"{{"ts":"2026-12-23T06:00:00Z","actor":"{}","action":"{}","ref":"{}"}}"#,
            crate::watchdog::WATCHDOG_ACTOR,
            dialog::NOTICE_ACTION,
            dialog::notice_ref(EPISODE, "main")
        ))
        .expect("SETUP: a receipt");
        let told = [receipt];
        for (lead, snapshot, due) in [
            (Idle, &[][..], true),
            (Idle, &told[..], false),
            (Dead, &[][..], false),
            (HumanPrompt, &[][..], false),
        ] {
            let verdicts = [
                ("worker.1".to_owned(), seat(Idle)),
                ("main".to_owned(), seat(lead)),
            ];
            assert_eq!(
                lead_due(&verdicts, snapshot, EPISODE, "main"),
                due,
                "{lead:?} told={}",
                !snapshot.is_empty()
            );
        }
    }
}
