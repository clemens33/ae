//! The one seat a refresh works on: how it is placed and admitted, and what is
//! read of it again before every step that relies on it.

use super::Ask;
use crate::archive::canonical_uuid;
use crate::policy::files::{self, OnDisk};
use crate::policy::{Proof, Verdict};
use crate::procs::{self, Place};
use crate::refresh_facts::{
    self as facts, Baseline, Failed, Fault, Look, Phase, Refusal, Refused, Run,
};
use crate::run::{instructions, refresh};
use crate::seat_relaunch::Target;
use crate::time::Timestamp;
use crate::tool::ToolKind;
use crate::{meta, store, tracked, transport};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) type Admitted<T> = Result<T, Refused>;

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

/// The locks that keep an `ae compact`, the watchdog's instruction turns and a
/// watchdog that would not know their lock away from the seat for the whole
/// run.
pub(super) struct Held {
    _compact: File,
    _turns: File,
    _starts: crate::watchdog_lifecycle::Starts,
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
        let starts = crate::watchdog_lifecycle::hold_starts(&self.dir, Duration::ZERO);
        let starts = starts.or_else(|why| {
            refused(
                Refusal::Watchdog,
                format!("a watchdog of the session starts right now ({why})"),
            )
        })?;
        Ok(Held {
            _compact: compact,
            _turns: turns,
            _starts: starts,
        })
    }

    /// Whether every watchdog of the session keeps away from a held turn lock,
    /// by the helper that would start one.
    pub(super) fn watchdog_keeps_away(&self) -> Result<Option<store::NodeId>, String> {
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
        if let Some(who) =
            crate::conversation::holder(&self.dir, &self.target.slot, &self.conversation)
        {
            return refused(
                Refusal::NoConversation,
                format!("{who} records {}", self.conversation),
            );
        }
        refresh::conversation(&self.conversation).map_err(refresh::Gap::refusal)?;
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
            Some(other) => {
                // A lost folder leaves no render to compare. Name the folder then.
                if let Ok(bytes) = meta::read_bytes(&self.dir) {
                    self.work_dir(&bytes)?;
                }
                refused(
                    Refusal::Proof,
                    format!("instructions {}", other.shown().unwrap_or_default()),
                )
            }
            None => refused(Refusal::Proof, "the seat changed while ae read it"),
        }
    }

    /// The conversation file as it is before the stop, when an exact resume has
    /// all it needs: the recorded tool, the directory it works in, the start
    /// marker and that one readable file.
    pub(super) fn resumable(&self) -> Admitted<Baseline> {
        let bytes = meta::read_bytes(&self.dir)
            .or_else(|why| refused(Refusal::Tool, format!("its meta cannot be read: {why}")))?;
        let slot = self.target.slot.as_str();
        let dir = self.work_dir(&bytes);
        let seat = match crate::run::read_seat(&self.dir, slot, None) {
            Ok(seat) if seat.tool == seat.recorded_tool && seat.tool == self.tool => seat,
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
        };
        let project = dir?;
        let path = refresh::records(
            &self.dir,
            &bytes,
            slot,
            self.tool,
            &self.conversation,
            &project,
        )
        .map_err(refresh::Gap::refusal)?;
        crate::run::prove_retained_store(slot, &seat)
            .map_err(|why| Refused::new(Refusal::Store, why))?;
        path.map_or_else(|| self.store_file(), Ok)
            .and_then(|path| Baseline::read(self.tool, &self.conversation, &path))
            .or_else(|why| refused(Refusal::Store, why))
    }

    /// The directory a restart runs in: the seat's own, else the session's.
    fn work_dir(&self, bytes: &[u8]) -> Admitted<PathBuf> {
        let wrong = |why: String| Refused::new(Refusal::WorkDir, why);
        let session = crate::seat_relaunch::usable_work_dir(bytes).map_err(wrong)?;
        refresh::work_dir(bytes, &self.target.slot, &session).map_err(refresh::Gap::refusal)
    }

    /// The one file that holds the seat's conversation.
    pub(super) fn store_file(&self) -> Result<PathBuf, String> {
        let bytes = meta::read_bytes(&self.dir).map_err(|why| why.to_string())?;
        let home = refresh::home(&bytes, &self.target.slot).map_err(|gap| gap.refusal().detail)?;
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
        look_at(&sample, &self.binary)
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
        self.placed()?;
        if self.start().as_deref() == Some(start) {
            Ok(())
        } else {
            Err("another process runs in its pane".to_owned())
        }
    }

    /// Whether the records and the pane still are those of this seat and of its
    /// session, whatever runs there.
    pub(super) fn placed(&self) -> Result<(), String> {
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
        let seen = transport::observe_viewer(&self.target.server, &self.target.pane);
        if seen.is_some_and(|seen| self.carried(&seen)) {
            Ok(())
        } else {
            Err("its pane does not carry the seat's session, slot and name".to_owned())
        }
    }

    /// Whether a pane that shows `seen` is this seat's.
    fn carried(&self, seen: &crate::tmux::ObservedViewer) -> bool {
        seen.session.as_deref() == Some(self.session.as_str())
            && seen.slot.as_deref() == Some(self.target.slot.as_str())
            && seen.agent.as_deref() == Some(self.target.agent.as_str())
            && matches!(&seen.session_uuid, crate::tmux::OptionReading::Set(uuid)
                if canonical_uuid(uuid) == self.uuid)
    }

    /// Whether no tmux client gave the seat's pane input since `began`.
    pub(super) fn untouched(&self, began: Timestamp) -> Admitted<()> {
        let clients = transport::observe_clients_whole(&self.target.server);
        facts::untouched(clients.as_deref(), &self.target.pane, began.epoch())
    }

    /// Whether an ended tool left the pane at its shell.
    pub(super) fn at_shell(&self) -> bool {
        let Target {
            slot, pane, server, ..
        } = &self.target;
        crate::deliver::observe_pane_liveness(server, &self.dir, pane, slot)
            == crate::deliver::PaneLiveness::Dead
    }

    /// Whether `proof` is bound to start `start` as the records read now, in
    /// every member: session, seat, tool, store, launch and conversation.
    pub(super) fn binds(&self, proof: &Proof, start: &str) -> bool {
        let slot = &self.target.slot;
        start
            .strip_prefix(&format!("{slot}:{}:", self.launch))
            .zip(meta::read_bytes(&self.dir).ok())
            .and_then(|(process, bytes)| files::binding_of(&bytes, slot, process))
            .is_some_and(|now| now == proof.binding && now.conversation == self.conversation)
    }

    /// What the update turns of this launch left in the records, `None` while
    /// one is open.
    pub(super) fn turns(&self) -> Option<[Option<String>; 2]> {
        let bytes = meta::read_bytes(&self.dir).ok()?;
        meta::instructions_turns(&bytes, &self.target.slot, &self.launch)
    }

    /// The proof that `_run` wrote for start `new`: an exact resume of this
    /// conversation with text on its argv, recorded past the first `since`
    /// bytes of the journal.
    pub(super) fn left_proof(&self, new: &str, since: usize) -> Result<Proof, Failed> {
        let not = |detail: &str| Failed::new(Fault::NotResumed, detail);
        let events = store::open(&self.dir).complete_records();
        let later = events.get(since..).unwrap_or_default();
        if !facts::chose_resume(later, new, &self.conversation) {
            return Err(not("its start did not record an exact resume"));
        }
        let OnDisk::Proof(proof) = files::read_proof(&self.dir, &self.target.slot) else {
            return Err(not("its start left no proof of the text it got"));
        };
        if !self.binds(&proof, new) || proof.handed().render.is_none() {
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

/// One reading of the screen of `sample`'s seat under its release proof, `None`
/// when tmux gave none. `ae refresh` judges it, and so does the hint that names
/// that command.
pub(crate) fn look_at(sample: &crate::autotrust::SampleSeat<'_>, binary: &str) -> Option<Look> {
    let tool = sample.tool;
    let model = tool.input_model();
    let ((styled, prompt), release) = crate::autotrust::seat_sample(sample, || {
        let (styled, prompt) =
            crate::deliver::prompt_hold(sample.server, sample.pane, model, Some(tool));
        Some((styled?, prompt))
    })?;
    let screen = crate::sgr::plain_text(&styled);
    Some(Look {
        tool,
        binary: binary.to_owned(),
        state: crate::harness_state::classify_seat(&screen, tool, &release),
        input: crate::deliver::region::occupancy(&styled, model),
        screen,
        prompt,
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture owns its scratch session directory"
)]
mod tests {
    use super::*;
    use crate::conversation::{self, Record, Start};
    use crate::policy::{Binding, Handed};

    const ID: &str = "11111111-1111-4111-8111-111111111111";
    const START: &str = "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11:MonDec2210";
    const IMPLICIT: &str = "implicit:@/a\nconfig_home_base.main=@";

    #[test]
    fn a_pane_stamped_for_another_seat_is_not_this_one() {
        use crate::tmux::{ObservedViewer, OptionReading};
        let rig = Rig::new("stamps");
        let own = ObservedViewer {
            slot: Some("main".to_owned()),
            session: Some("s".to_owned()),
            agent: Some("lead".to_owned()),
            session_uuid: OptionReading::Set(ID.to_owned()),
            socket_path: Some("/sock".to_owned()),
        };
        assert!(rig.0.carried(&own));
        let changes: [fn(&mut ObservedViewer); 6] = [
            |seen| seen.slot = Some("spawned.0".to_owned()),
            |seen| seen.slot = None,
            |seen| seen.session = Some("t".to_owned()),
            |seen| seen.agent = Some("scout".to_owned()),
            |seen| seen.session_uuid = OptionReading::Vacant,
            |seen| {
                seen.session_uuid =
                    OptionReading::Set("22222222-2222-4222-8222-222222222222".to_owned());
            },
        ];
        for (at, change) in changes.iter().enumerate() {
            let mut seen = own.clone();
            change(&mut seen);
            assert!(!rig.0.carried(&seen), "change {at}");
        }
    }

    /// A seat of its own session directory, below a root of its own: the
    /// sessions of one root refuse each other's conversations. A test that
    /// reaches its pane first gives it a private server.
    struct Rig(Seat);

    impl Rig {
        fn new(tag: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ae-refresh-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let dir = root.join("s");
            std::fs::create_dir_all(&dir).expect("a session directory");
            Self(Seat {
                dir,
                session: "s".to_owned(),
                uuid: ID.to_owned(),
                target: Target {
                    agent: "lead".to_owned(),
                    slot: "main".to_owned(),
                    pane: "%0".to_owned(),
                    server: crate::inventory::ServerId::Ambient,
                },
                binary: "claude".to_owned(),
                tool: ToolKind::Claude,
                launch: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned(),
                conversation: ID.to_owned(),
            })
        }

        fn proof(&self, proof: &Proof) {
            files::write_proof(&self.0.dir, "main", proof).expect("a proof");
        }

        fn chose(&self, start: Start) {
            let reference = conversation::reference(&Record {
                start,
                start_key: "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11".to_owned(),
                prior: None,
                id: ID.to_owned(),
            });
            let row = format!(
                "{{\"ts\":\"2026-12-23T06:00:01Z\",\"actor\":\"watchdog\",\"action\":\"{}\",\"ref\":\"{reference}\"}}\n",
                conversation::action(start)
            );
            store::open(&self.0.dir)
                .append_event(&row)
                .expect("a journal row");
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            if let Some(root) = self.0.dir.parent() {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }

    fn binding(start: &str) -> Binding {
        Binding {
            session_id: ID.to_owned(),
            seat: "lead".to_owned(),
            tool: "claude".to_owned(),
            store: "/home/x/.claude".to_owned(),
            launch_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned(),
            start: start.to_owned(),
            conversation: ID.to_owned(),
        }
    }

    fn handed(render: Option<char>) -> Handed {
        Handed {
            render: render.map(|letter| letter.to_string().repeat(64)),
            spend: None,
        }
    }

    fn why<T>(admitted: Admitted<T>) -> Option<Refusal> {
        admitted.err().map(|refused| refused.why)
    }

    #[test]
    fn a_seat_that_no_resume_can_repair_is_refused_by_its_own_records() {
        let mut rig = Rig::new("owes");
        rig.0.tool = ToolKind::Grok;
        assert_eq!(why(rig.0.owes()), Some(Refusal::Tool));
        std::fs::write(rig.0.dir.join("policy.main"), "damage").expect("a damaged proof");
        assert_eq!(why(rig.0.owes()), Some(Refusal::Proof), "before the tool");

        let mut full = Proof::fresh(binding(START), handed(Some('a')));
        for letter in "0123456789abcdef".chars() {
            full.possibly_pasted(&format!("{letter}0").repeat(32));
            full.possibly_pasted(&format!("{letter}1").repeat(32));
        }
        rig.proof(&full);
        let refused = rig.0.owes().expect_err("too many texts");
        assert_eq!(refused.why, Refusal::Overflow);
        assert!(refused.detail.contains("fresh conversation"));

        for id in ["", "pending", "a b"] {
            rig.0.conversation = id.to_owned();
            let refused = why(rig.0.owes());
            assert_eq!(refused, Some(Refusal::NoConversation), "{id:?}");
        }
    }

    #[test]
    fn refresh_proves_the_recorded_seat_directory_or_inherits_the_session_directory() {
        let rig = Rig::new("dirs");
        let (work, own) = (rig.0.dir.join("work"), rig.0.dir.join("own"));
        for dir in [&work, &own] {
            std::fs::create_dir(dir).expect("a directory");
        }
        let work = std::fs::canonicalize(work).expect("session path");
        let own = std::fs::canonicalize(own).expect("seat path");
        let judged = |rows: &str| {
            let meta = format!(
                "session=s\nseat.main=lead\nwork_dir={}\n{rows}",
                work.display()
            );
            rig.0.work_dir(meta.as_bytes())
        };
        let explicit =
            |dir: &std::path::Path| judged(&format!("work_dir.main={}\n", dir.display()));
        assert_eq!(judged(""), Ok(work.clone()));
        assert_eq!(explicit(&work), Ok(work.clone()));
        assert_eq!(
            judged(&format!("work_dir.peer={}\n", own.display())),
            Ok(work.clone())
        );
        assert_eq!(explicit(&own), Ok(own));
        assert_eq!(why(judged("work_dir.main\n")), Some(Refusal::WorkDir));
        let gone = why(rig
            .0
            .work_dir(b"session=s\nwork_dir=/nonexistent/ae\nseat.main=lead\n"));
        assert_eq!(gone, Some(Refusal::WorkDir));
    }

    #[test]
    fn a_seat_without_a_recorded_store_names_no_conversation_file() {
        let rig = Rig::new("store");
        let home = rig.0.dir.join("home");
        let work = rig.0.dir.join("work");
        std::fs::create_dir(&work).expect("a directory");
        let meta = |rows: &str| {
            let text = format!(
                "session=s\nwork_dir={}\nseat.main=lead\nagent_bin.main=claude\n{rows}",
                work.display()
            );
            std::fs::write(rig.0.dir.join("meta"), text).expect("a meta");
            rig.0.store_file()
        };
        assert!(meta("").is_err(), "no store on record");
        assert!(meta("config_home.main=absent\n").is_err());
        let row = format!("config_home.main={}\n", home.display());
        assert!(meta(&row).is_err(), "no file in it");
        let canonical = crate::doors::canonical_strict_dir(&work).expect("the directory");
        let project = home
            .join("projects")
            .join(crate::carry::project_key(&canonical));
        std::fs::create_dir_all(&project).expect("a project");
        let file = project.join(format!("{ID}.jsonl"));
        std::fs::write(&file, "{}\n").expect("a transcript");
        assert_eq!(meta(&row), Ok(file));
    }

    #[test]
    fn only_the_proof_of_an_exact_resume_with_text_is_a_baseline() {
        let rig = Rig::new("left");
        let meta = |store: &str| {
            let text = format!(
                "session=s\nsession_id={ID}\nseat.main=lead\nagent_bin.main=claude\n\
                 config_home.main={store}\nlaunch_id.main=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa\nharness_session.main={ID}\n"
            );
            std::fs::write(rig.0.dir.join("meta"), text).expect("a meta");
        };
        meta("/home/x/.claude");
        let left = || rig.0.left_proof(START, 0).map_err(|failed| failed.why);
        let good = Proof::unproved(binding(START), handed(Some('c')));
        rig.proof(&good);
        assert_eq!(left(), Err(Fault::NotResumed), "no record of the start");
        rig.chose(Start::Unproven);
        assert_eq!(left(), Err(Fault::NotResumed), "not an exact resume");
        rig.chose(Start::Resumed);
        assert_eq!(left(), Ok(good));
        let since = store::open(&rig.0.dir).complete_records().len();
        for since in [since, since + 1] {
            let old = rig.0.left_proof(START, since);
            assert!(old.is_err(), "a row from before the stop proves nothing");
        }
        meta("/home/y/.claude");
        assert_eq!(left(), Err(Fault::NotResumed), "another store");
        meta("/home/x/.claude");

        // The start could not write its own proof, so the old one stands.
        rig.proof(&Proof::unproved(
            binding("main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:9:MonDec2209"),
            handed(Some('c')),
        ));
        assert_eq!(left(), Err(Fault::NotResumed));
        rig.proof(&Proof::unproved(binding(START), handed(None)));
        assert_eq!(left(), Err(Fault::NotResumed), "no text on its argv");
        std::fs::remove_file(rig.0.dir.join("policy.main")).expect("the proof");
        assert_eq!(left(), Err(Fault::NotResumed));

        let mut full = Proof::fresh(binding(START), handed(Some('c')));
        for letter in "0123456789abcdef".chars() {
            full.possibly_pasted(&format!("{letter}0").repeat(32));
            full.possibly_pasted(&format!("{letter}1").repeat(32));
        }
        rig.proof(&full);
        assert_eq!(left(), Err(Fault::Exposed));
    }

    #[test]
    fn only_a_plain_session_directory_with_a_recorded_id_has_a_seat() {
        let rig = Rig::new("place");
        let root = &rig.0.dir;
        let ask = |session: &str| Ask {
            session: session.to_owned(),
            agent: Some("scout".to_owned()),
            expect: None,
        };
        let detail = |session: &str| {
            let refused = place(root, &ask(session), false).err().expect("no seat");
            assert_eq!(refused.why, Refusal::Seat);
            refused.detail
        };
        for (session, id) in [("good", ID), ("bare", "")] {
            let dir = session_dir(root, session);
            std::fs::create_dir_all(&dir).expect("a session directory");
            let text = format!("session={session}\nsession_id={id}\nseat.main=lead\n");
            std::fs::write(dir.join("meta"), text).expect("a meta");
        }
        std::os::unix::fs::symlink(session_dir(root, "good"), session_dir(root, "linked"))
            .expect("a link");
        assert_eq!(detail("good"), "'good' has no seat scout");
        for session in ["bare", "linked"] {
            assert_eq!(
                detail(session),
                format!("there is no session '{session}' with a recorded id")
            );
        }
    }

    #[test]
    fn a_seat_is_at_its_shell_only_when_no_tool_holds_the_pane() {
        let tmux = crate::transport::quietwd_spec::Rig::new("atshell");
        let mut rig = Rig::new("atshell");
        rig.0.target.server = tmux.server.clone();
        rig.0.target.pane.clone_from(&tmux.pane);
        let text = "session=s\nwork_dir=/\nseat.main=lead\nagent_bin.main=claude\n";
        std::fs::write(rig.0.dir.join("meta"), text).expect("a meta");
        // A pane starts its command through a shell, and on Linux that shell
        // stays the parent of a plain command: replace it, then wait.
        let runs = |wanted: fn(&str) -> bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let format = "#{pane_current_command}";
                let seen = tmux.must(&["display-message", "-p", "-t", &tmux.pane, format]);
                if wanted(seen.trim()) {
                    break;
                }
                assert!(std::time::Instant::now() < until, "the pane runs {seen}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        tmux.must(&["respawn-pane", "-k", "-t", &tmux.pane, "exec sleep 600"]);
        runs(|command| command == "sleep");
        assert!(!rig.0.at_shell(), "a program holds the pane");
        tmux.must(&["respawn-pane", "-k", "-t", &tmux.pane, "exec sh"]);
        runs(|command| !command.is_empty() && procs::command_is_shell(command));
        assert!(rig.0.at_shell(), "only a shell is left");
    }

    #[test]
    fn a_watchdog_of_an_older_ae_is_not_said_to_keep_away_from_the_seat() {
        let tmux = crate::transport::quietwd_spec::Rig::new("keepsaway");
        let mut rig = Rig::new("keepsaway");
        rig.0.target.server = tmux.server.clone();
        rig.0.session = "current".to_owned();
        assert_eq!(rig.0.watchdog_keeps_away(), Ok(None), "no watchdog");
        std::fs::write(rig.0.dir.join(".shepherd.pid"), "1\n").expect("an old registration");
        let said = rig.0.watchdog_keeps_away().expect_err("an older ae");
        assert!(said.contains("runs an older ae"), "{said}");
    }

    #[test]
    fn a_seat_whose_profile_runs_another_tool_is_not_resumed() {
        let mut rig = Rig::new("tool");
        let work = rig.0.dir.join("work");
        std::fs::create_dir(&work).expect("a directory");
        let config = rig.0.dir.join("config");
        let text = format!(
            "session=s\nwork_dir={}\nconfig={}\nseat.main=lead\nprofile.main=cl\nagent_bin.main=claude\n",
            work.display(),
            config.display()
        );
        std::fs::write(rig.0.dir.join("meta"), text).expect("a meta");
        let runs = |tool: &str| {
            let text = format!("[clients]\n{tool} = {tool}\n\n[profiles]\ncl = \"{tool}\"\n");
            std::fs::write(&config, text).expect("a config");
        };
        runs("claude");
        assert_eq!(why(rig.0.resumable()), Some(Refusal::StartMarker));
        runs("codex");
        assert_eq!(why(rig.0.resumable()), Some(Refusal::Tool));
        // The records changed after the seat was placed.
        runs("claude");
        rig.0.tool = ToolKind::Codex;
        assert_eq!(why(rig.0.resumable()), Some(Refusal::Tool));
    }

    /// A seat of `tool` that recorded store `a` and whose default home is a link to `leads`, and
    /// whether a start accepts that. Store `b` holds the same conversation: only the link differs.
    fn linked(tag: &str, tool: ToolKind, leads: &str, rows: &str) -> std::io::Result<(bool, Rig)> {
        let (mut rig, name) = (Rig::new(tag), tool.as_str());
        (rig.0.dir, rig.0.tool) = (std::fs::canonicalize(&rig.0.dir)?, tool);
        let home = rig.0.dir.join("home");
        let row = format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{ID}\"}}}}\n");
        for path in ["sessions/2026/12/23/rollout-", "projects/-/"] {
            for store in ["a", "b"] {
                let file = home.join(format!("{store}/{path}{ID}.jsonl"));
                std::fs::create_dir_all(file.with_file_name(""))?;
                std::fs::write(file, &row)?;
            }
        }
        std::os::unix::fs::symlink(home.join(leads), home.join(format!(".{name}")))?;
        let meta = format!(
            "session=s\nwork_dir=/\nconfig=@/config\nseat.main=lead\nprofile.main=cx\n\
             agent_bin.main={name}\nharness_session.main={ID}\nconfig_home.main={rows}\n"
        )
        .replace('@', &home.to_string_lossy());
        std::fs::write(rig.0.dir.join("meta"), meta)?;
        let config = format!("[clients]\n{name} = {name}\n\n[profiles]\ncx = \"{name}\"\n");
        std::fs::write(home.join("config"), config)?;
        std::fs::write(crate::run::started_marker(&rig.0.dir, "main"), "")?;
        Ok((crate::run::build(&rig.0.dir, "main").is_ok(), rig))
    }

    #[test]
    fn a_default_home_that_leads_to_another_store_is_refused_before_the_stop() {
        let refusals = [ToolKind::Codex, ToolKind::Claude].map(|tool| {
            let arm = format!("setup {tool:?}: a start refuses a link to store b");
            let (starts, rig) = linked("relinked", tool, "b", IMPLICIT).expect(&arm);
            assert!(!starts, "{arm}");
            why(rig.0.resumable())
        });
        assert_eq!(refusals, [Some(Refusal::Store); 2], "Codex and Claude");
    }

    #[test]
    fn the_recorded_store_an_explicit_store_and_a_slim_seat_keep_their_answer() {
        for tool in [ToolKind::Codex, ToolKind::Claude] {
            for (leads, rows) in [("a", IMPLICIT), ("../home/a", IMPLICIT), ("b", "@/a")] {
                let arm = format!("setup {tool:?} {leads}: a start accepts store a");
                let (starts, rig) = linked("samestore", tool, leads, rows).expect(&arm);
                assert!(starts, "{arm}");
                assert_eq!(why(rig.0.resumable()), None, "{tool:?} {leads}");
            }
        }
        let slim = format!("{IMPLICIT}\nslim.main=on");
        let (_, rig) = linked("samestore", ToolKind::Codex, "b", &slim).expect("setup: slim");
        assert_eq!(why(rig.0.resumable()), Some(Refusal::Tool), "a slim seat");
    }
}
