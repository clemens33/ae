//! The one seat a refresh works on: how it is placed and admitted, and what is
//! read of it again before every step that relies on it.

use super::Ask;
use crate::archive::canonical_uuid;
use crate::policy::files::{self, OnDisk};
use crate::policy::{Proof, Verdict};
use crate::procs::{self, Place};
use crate::refresh_facts::{self as facts, Failed, Fault, Look, Phase, Refusal, Refused, Run};
use crate::run::instructions;
use crate::seat_relaunch::Target;
use crate::time::Timestamp;
use crate::tool::ToolKind;
use crate::{meta, store, tracked, transport};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Admitted<T> = Result<T, Refused>;

fn refused<T>(why: Refusal, detail: impl Into<String>) -> Admitted<T> {
    Err(Refused::new(why, detail))
}

fn session_dir(root: &Path, session: &str) -> PathBuf {
    crate::inventory::Roots::under(root)
        .sessions()
        .join(session)
}

/// The canonical uuid the session `name` records, empty without one.
pub(super) fn recorded_uuid(root: &Path, name: &str) -> String {
    if !crate::config::is_session_name(name) {
        return String::new();
    }
    let bytes = meta::read_bytes(&session_dir(root, name)).unwrap_or_default();
    canonical_uuid(&crate::lifecycle::meta_value(&bytes, "session_id"))
}

/// The seat, named and placed.
pub(super) struct Seat {
    pub(super) dir: PathBuf,
    pub(super) session: String,
    pub(super) uuid: String,
    pub(super) target: Target,
    pub(super) binary: String,
    pub(super) tool: ToolKind,
    pub(super) launch: String,
    pub(super) conversation: String,
}

/// The locks that keep an `ae compact` and the watchdog's instruction turns
/// away from the seat for the whole run.
pub(super) struct Held {
    _compact: File,
    _turns: File,
}

/// Name and place the seat `ask` means. `bound` is the form that must carry
/// the session's uuid.
pub(super) fn place(root: &Path, ask: &Ask, bound: bool) -> Admitted<Seat> {
    let session = ask.session.as_str();
    let uuid = recorded_uuid(root, session);
    match &ask.expect {
        Some(expect) if *expect != uuid => {
            return refused(
                Refusal::Uuid,
                format!("session '{session}' does not record the uuid {expect}"),
            );
        }
        None if bound => {
            return refused(
                Refusal::Uuid,
                "the orchestrator names the session's uuid with --expect-uuid",
            );
        }
        _ => {}
    }
    let dir = session_dir(root, session);
    if uuid.is_empty() || !crate::archive::retained::plain_dir(&dir) {
        return refused(
            Refusal::Seat,
            format!("there is no session '{session}' with a recorded id"),
        );
    }
    let bytes = meta::read_bytes(&dir)
        .or_else(|why| refused(Refusal::Seat, format!("its meta cannot be read: {why}")))?;
    let parsed = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let entry = parsed.roster().iter().find(|entry| match &ask.agent {
        Some(agent) => entry.name == *agent,
        None => entry.slot == "main",
    });
    let Some(entry) = entry else {
        let named = ask.agent.as_deref().unwrap_or("in the main slot");
        return refused(Refusal::Seat, format!("'{session}' has no seat {named}"));
    };
    if instructions::is_charter_seat(&dir, &entry.slot) {
        return refused(
            Refusal::Seat,
            "the orchestrator's own seat has no refresh; stop it and run ae orchestrator",
        );
    }
    let target = crate::reseat::resolve(&dir, &entry.name, session)
        .or_else(|why| refused(Refusal::Seat, why))?;
    if target.slot != entry.slot {
        return refused(
            Refusal::Seat,
            format!("no one pane runs '{}' in slot {}", entry.name, entry.slot),
        );
    }
    let tracked::LaunchRow::Token(launch) = tracked::launch_row(&bytes, &entry.slot) else {
        return refused(Refusal::Seat, "it records no single launch");
    };
    let binary = entry.binary.clone().unwrap_or_default();
    Ok(Seat {
        session: session.to_owned(),
        uuid,
        target,
        tool: ToolKind::from_binary_name(&binary),
        binary,
        launch: launch.to_owned(),
        conversation: entry.harness_session.clone().unwrap_or_default(),
        dir,
    })
}

impl Seat {
    /// Take the locks of a whole run, or name who holds one.
    pub(super) fn hold(&self) -> Admitted<Held> {
        let compact = self.dir.join(crate::seatcompact_run::LOCK_NAME);
        let compact = store::lock(&compact, Duration::ZERO).or_else(|why| {
            refused(
                Refusal::CompactLock,
                format!("another refresh or ae compact works on this session ({why})"),
            )
        })?;
        let turns = files::turn_lock(&self.dir, &self.target.slot).or_else(|why| {
            refused(
                Refusal::TurnLock,
                format!("the watchdog hands this seat an instructions update ({why})"),
            )
        })?;
        Ok(Held {
            _compact: compact,
            _turns: turns,
        })
    }

    /// Whether every watchdog of the session keeps away from a held turn lock.
    pub(super) fn watchdog_keeps_away(&self) -> Result<(), String> {
        crate::watchdog_lifecycle::knows_turn_lock(&self.target.server, &self.session, &self.dir)
    }

    /// The seat's running start, `<slot>:<launch>:<pid>:<identity>`.
    pub(super) fn start(&self) -> Option<String> {
        let pane = transport::observe_pane_probe(&self.target.server, &self.target.pane)?.pid?;
        let key = crate::autotrust::start_of(
            &procs::snapshot()?,
            pane,
            (&self.target.slot, &self.launch),
            &self.binary,
        )?;
        let pid = key.rsplit(':').next()?.parse().ok()?;
        match procs::starts()?.of(Some(pane), pid) {
            Place::Inside(identity) => Some(format!("{key}:{identity}")),
            Place::Gone | Place::Unknown => None,
        }
    }

    /// The seat's running start, once ae has shown that ending it does not end
    /// this command.
    pub(super) fn endable(&self) -> Admitted<String> {
        let pane = transport::observe_pane_probe(&self.target.server, &self.target.pane)
            .and_then(|probe| probe.pid);
        crate::reseat::stands_clear(pane, procs::snapshot().as_deref())
            .or_else(|why| refused(Refusal::Caller, why))?;
        self.start().map_or_else(
            || {
                refused(
                    Refusal::Seat,
                    "ae cannot prove that its recorded tool runs in its pane",
                )
            },
            Ok,
        )
    }

    /// Whether the seat's instructions are stale or not proved, which is all a
    /// refresh repairs.
    pub(super) fn owes(&self) -> Admitted<()> {
        if !crate::launch::id_probeable(&self.conversation) {
            return refused(
                Refusal::NoConversation,
                "it records no conversation that ae could resume",
            );
        }
        let slot = self.target.slot.as_str();
        let held = files::read_proof(&self.dir, slot);
        if matches!(&held, OnDisk::Proof(proof) if proof.overflowed()) {
            return refused(
                Refusal::Overflow,
                "it was handed more instruction texts than ae can name; it needs a fresh conversation",
            );
        }
        if matches!(held, OnDisk::Damaged | OnDisk::Blocked(_)) {
            return refused(Refusal::Proof, "the proof of its instructions is damaged");
        }
        if !self.tool.proves_instructions() {
            return refused(
                Refusal::Tool,
                format!("ae has not measured a refresh of {}", self.tool.as_str()),
            );
        }
        let pane = transport::observe_pane_probe(&self.target.server, &self.target.pane)
            .and_then(|probe| probe.pid);
        let starts = instructions::starts(std::iter::once(&held));
        let observed = meta::read_bytes(&self.dir).ok().and_then(|bytes| {
            instructions::observe(&self.dir, &bytes, (slot, pane), &held, starts.as_ref())
        });
        match observed.map(|observed| observed.verdict) {
            Some(Verdict::Stale | Verdict::NotProved) => Ok(()),
            Some(Verdict::Current) => refused(
                Refusal::Current,
                "its instructions are current, so there is nothing to refresh",
            ),
            Some(Verdict::PendingConversation) => refused(
                Refusal::NoConversation,
                "its conversation id is not captured yet",
            ),
            Some(other) => refused(
                Refusal::Proof,
                format!("instructions {}", other.shown().unwrap_or_default()),
            ),
            None => refused(Refusal::Proof, "the seat changed while ae read it"),
        }
    }

    /// Whether an exact resume has all it needs: the recorded tool, the
    /// session's own directory, the start marker and the one conversation file.
    pub(super) fn resumable(&self) -> Admitted<()> {
        let bytes = meta::read_bytes(&self.dir)
            .or_else(|why| refused(Refusal::Tool, format!("its meta cannot be read: {why}")))?;
        let slot = self.target.slot.as_str();
        let dir = self.work_dir(&bytes);
        match crate::run::read_seat(&self.dir, slot, None) {
            Ok(seat) if seat.tool == seat.recorded_tool && seat.tool == self.tool => {}
            Ok(seat) => {
                return refused(
                    Refusal::Tool,
                    format!(
                        "its profile runs {} now, and its records say {}",
                        seat.tool.as_str(),
                        self.tool.as_str()
                    ),
                );
            }
            // A directory that is gone fails this read too.
            Err(why) => return dir.and_then(|_| refused(Refusal::Tool, why)),
        }
        dir?;
        let marker = crate::run::started_marker(&self.dir, slot);
        if !matches!(
            store::read_nofollow_capped(&marker, MARKER_CAP),
            Ok(store::SourceRead::Ready(_))
        ) {
            return refused(
                Refusal::StartMarker,
                "its start marker is gone, so a start would open a fresh conversation",
            );
        }
        self.store_file()
            .map(|_| ())
            .or_else(|why| refused(Refusal::Store, why))
    }

    /// The directory a restart runs in, when it is the seat's own too.
    fn work_dir(&self, bytes: &[u8]) -> Admitted<PathBuf> {
        let wrong = |why: String| refused(Refusal::WorkDir, why);
        let session = crate::seat_relaunch::usable_work_dir(bytes).or_else(wrong)?;
        let canonical = |dir: &str| {
            crate::doors::canonical_strict_dir(Path::new(dir))
                .or_else(|why| refused(Refusal::WorkDir, format!("{dir}: {why}")))
        };
        let session = canonical(&session)?;
        match meta::raw_seat_work_dir(bytes, &self.target.slot).or_else(wrong)? {
            Some(own) if canonical(&own)? != session => refused(
                Refusal::WorkDir,
                format!(
                    "it works in {own}, and a restart runs in {}",
                    session.display()
                ),
            ),
            _ => Ok(session),
        }
    }

    /// The one file that holds the seat's conversation.
    pub(super) fn store_file(&self) -> Result<PathBuf, String> {
        let bytes = meta::read_bytes(&self.dir).map_err(|why| why.to_string())?;
        let parsed = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        let home = parsed
            .roster()
            .iter()
            .find(|entry| entry.slot == self.target.slot)
            .and_then(|entry| match &entry.config_home {
                meta::RecordedConfigHome::Path(home) | meta::RecordedConfigHome::Implicit(home) => {
                    Some(home.clone())
                }
                _ => None,
            })
            .ok_or("it records no directory that holds its conversation")?;
        let work_dir = self.work_dir(&bytes).map_err(|refused| refused.detail)?;
        crate::run::conversation_file(self.tool, &self.conversation, &home, &work_dir)
    }

    /// Whether the seat declared `working --until` a time that has not come.
    pub(super) fn undeclared(&self) -> Admitted<()> {
        match crate::state::quiet_until(&self.dir, &self.target.agent) {
            Some(until) if until > Timestamp::now() => refused(
                Refusal::Working,
                format!("it declared that it works until {until}"),
            ),
            _ => Ok(()),
        }
    }

    /// One reading of the seat's screen, `None` when tmux gave none.
    pub(super) fn look(&self) -> Option<Look> {
        let Target {
            slot, pane, server, ..
        } = &self.target;
        let sample = crate::autotrust::SampleSeat {
            server,
            pane,
            dir: &self.dir,
            session: &self.session,
            slot,
            tool: self.tool,
        };
        let model = self.tool.input_model();
        let ((styled, prompt), release) = crate::autotrust::seat_sample(&sample, || {
            let (styled, prompt) =
                crate::deliver::prompt_hold(server, pane, model, Some(self.tool));
            Some((styled?, prompt))
        })?;
        let screen = crate::sgr::plain_text(&styled);
        Some(Look {
            tool: self.tool,
            binary: self.binary.clone(),
            state: crate::harness_state::classify_seat(&screen, self.tool, &release),
            input: crate::deliver::region::occupancy(&styled, model),
            screen,
            prompt,
        })
    }

    /// Whether the seat is at rest now.
    pub(super) fn quiet(&self) -> Admitted<()> {
        self.look().map_or_else(
            || refused(Refusal::UnknownFrame, "ae could not read the pane"),
            |look| facts::quiet(&look),
        )
    }

    /// Whether the pane, the records and the process are still those of
    /// `start`.
    pub(super) fn still(&self, start: &str) -> Result<(), String> {
        let bytes = meta::read_bytes(&self.dir).map_err(|why| why.to_string())?;
        let row = |key: &str| meta::sole_value(&bytes, key);
        let slot = &self.target.slot;
        let recorded = canonical_uuid(&crate::lifecycle::meta_value(&bytes, "session_id"))
            == self.uuid
            && row(&format!("seat.{slot}")) == Some(self.target.agent.as_bytes())
            && row(&format!("launch_id.{slot}")) == Some(self.launch.as_bytes())
            && row(&format!("harness_session.{slot}")) == Some(self.conversation.as_bytes());
        if !recorded {
            return Err("its records changed".to_owned());
        }
        let live =
            transport::observe_viewer(&self.target.server, &self.target.pane).is_some_and(|seen| {
                matches!(&seen.session_uuid, crate::tmux::OptionReading::Set(uuid)
                    if canonical_uuid(uuid) == self.uuid)
            });
        if !live {
            return Err("its pane does not carry the session's uuid".to_owned());
        }
        if self.start().as_deref() == Some(start) {
            Ok(())
        } else {
            Err("another process runs in its pane".to_owned())
        }
    }

    /// Whether no tmux client gave the seat's pane input since `began`.
    pub(super) fn untouched(&self, began: Timestamp) -> Admitted<()> {
        let clients = transport::observe_clients_whole(&self.target.server);
        facts::untouched(clients.as_deref(), &self.target.pane, began.epoch())
    }

    /// The proof of start `new`, which `_run` wrote for an exact resume of this
    /// conversation with text on its argv.
    pub(super) fn resumed_proof(&self, new: &str) -> Result<Proof, Failed> {
        let not = |detail: &str| Failed::new(Fault::NotResumed, detail);
        self.still(new).map_err(|why| not(&why))?;
        let events = store::open(&self.dir).complete_records();
        if !facts::chose_resume(&events, new, &self.conversation) {
            return Err(not("its start did not record an exact resume"));
        }
        let OnDisk::Proof(proof) = files::read_proof(&self.dir, &self.target.slot) else {
            return Err(not("its start left no proof of the text it got"));
        };
        if proof.binding.start != new
            || proof.binding.conversation != self.conversation
            || proof.handed().render.is_none()
        {
            return Err(not("the proof of its instructions is not of this start"));
        }
        if proof.overflowed() {
            return Err(Failed::new(
                Fault::Exposed,
                "it was handed more instruction texts than ae can name; it needs a fresh conversation",
            ));
        }
        Ok(proof)
    }

    /// The run id and the facts of every row this refresh writes.
    pub(super) fn run(&self, actor: &str) -> Run {
        Run {
            id: tracked::request_id(
                "refresh",
                Timestamp::now(),
                crate::seatcompact_run::entropy(),
            ),
            actor: actor.to_owned(),
            slot: self.target.slot.clone(),
            session: self.session.clone(),
            uuid: self.uuid.clone(),
            launch: self.launch.clone(),
            conversation: self.conversation.clone(),
        }
    }

    /// Append one row of `run`, durable when this returns.
    pub(super) fn log(
        &self,
        run: &Run,
        phase: Phase,
        facts: facts::Facts<'_>,
    ) -> Result<(), String> {
        store::open(&self.dir)
            .append_event(&run.row(Timestamp::now(), phase, facts))
            .map_err(|why| why.to_string())
    }
}

/// More than any start marker holds.
const MARKER_CAP: u64 = 4096;
