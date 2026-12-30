//! An agent whose tool ends soon after a start is told dead at the next look (slice earlydeath).
//!
//! ORACLE: the contract. For two looks after the newest start of a session, a bare shell counts as an
//! agent that still starts. The start row of an agent can prove that its own tool has already ended,
//! and then ae tells it in this look. The agents without a proof miss exactly one part of it each.
//!
//! Real looks at real shells on a private tmux server. The clock is the one of the test.

#![allow(
    clippy::disallowed_methods,
    reason = "the fixture writes only below its own private directory"
)]

use super::{Carry, Cycle, Knobs, SendHelper, read_events, schedwake, seat_launches};
use crate::birth;
use crate::conversation::{self, Record, Start};
use crate::effort_journal::{self, DiscardSeat};
use crate::events::Event;
use crate::meta::Meta;
use crate::procs;
use crate::store;
use crate::time::Timestamp;
use crate::transport::{observe_watch_panes, quietwd_spec::Rig};
use crate::watchdog::CycleClock;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DEAD: &str = "agent process dead — dropped to shell";
const SESSION_ID: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";
const CONVERSATION: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
/// When this run of the session began.
const BEGAN: i64 = -900;
/// A process number that no system gives.
const GONE: u32 = 4_000_000_001;

/// One session whose agents all show a bare shell. The first one is the lead. Each time is in seconds
/// from `newest`, the newest start of any agent.
struct Session {
    rig: Rig,
    dir: PathBuf,
    names: Vec<&'static str>,
    newest: i64,
    began: Instant,
}

impl Session {
    fn new(tag: &str, names: &[&'static str]) -> Self {
        let rig = Rig::new(tag);
        let dir = rig.path("session");
        std::fs::create_dir(&dir).expect("SETUP: the folder of the session");
        let session = Self {
            rig,
            dir,
            names: names.to_vec(),
            newest: Timestamp::now().epoch() - 1_000,
            began: Instant::now(),
        };
        for name in names {
            session.pane(name);
        }
        session.settle();
        session.meta(&format!("started={}", session.newest + BEGAN));
        store::open(&session.dir)
            .stamp_launch_attempt(session.newest)
            .expect("SETUP: the time of the newest start");
        session
    }

    /// The shell of `name`. Only `busy` has another program below it.
    fn pane(&self, name: &str) {
        let shell = match name {
            "busy" => "sleep 600 & read x",
            _ => "read x",
        };
        let slot = self.slot(name);
        let pane = if slot == "main" {
            let lead = self.rig.pane.as_str();
            let again = ["respawn-pane", "-k", "-t", lead, "sh", "-c", shell];
            self.rig.must(&again);
            lead.to_owned()
        } else {
            let new = ["new-window", "-d", "-P", "-F", "#{pane_id}"];
            let shell = ["-t", "=current:", "sh", "-c", shell];
            self.rig.must(&[new, shell].concat()).trim().to_owned()
        };
        for (option, value) in [("@ae_agent", name), ("@ae_slot", slot.as_str())] {
            self.rig
                .must(&["set-option", "-p", "-t", &pane, option, value]);
        }
    }

    fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let panes = observe_watch_panes(&self.rig.server, "current").unwrap_or_default();
            let table = procs::snapshot().unwrap_or_default();
            let settled = panes.iter().all(|pane| {
                let busy = pane.agent.as_deref() == Some("busy");
                !pane.current_command.is_empty()
                    && procs::command_is_shell(&pane.current_command)
                    && procs::has_any_descendant(&table, pane.pane_pid) == busy
            });
            if settled && panes.len() == self.names.len() {
                return;
            }
            assert!(Instant::now() < deadline, "SETUP: the shells: {panes:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The meta of a run whose begin is the row `began`.
    fn meta(&self, began: &str) {
        let mut text =
            format!("schema=2\nmode=local\nsession=current\nsession_id={SESSION_ID}\n{began}\n");
        for name in &self.names {
            let (slot, launch) = (self.slot(name), self.launch(name));
            let written = writeln!(
                text,
                "seat.{slot}={name}\nprofile.{slot}=p\nagent_bin.{slot}=claude\nlaunch_id.{slot}={launch}"
            );
            written.expect("SETUP: the rows of a seat");
        }
        std::fs::write(self.dir.join(store::META), text).expect("SETUP: the meta");
    }

    fn at(&self, name: &str) -> usize {
        let known = self.names.iter().position(|known| *known == name);
        known.expect("SETUP: an agent of the session")
    }

    fn slot(&self, name: &str) -> String {
        match self.at(name) {
            0 => "main".to_owned(),
            at => format!("spawned.{}", at - 1),
        }
    }

    /// The launch id that the meta has for `name` now.
    fn launch(&self, name: &str) -> String {
        format!("{:08}-0000-4000-8000-000000000001", self.at(name))
    }

    /// The launch id of an earlier seat of `name`.
    fn earlier(&self, name: &str) -> String {
        format!("{:08}-0000-4000-8000-000000000000", self.at(name))
    }

    fn time(&self, after: i64) -> Timestamp {
        Timestamp::from_epoch(self.newest + after)
    }

    fn append(&self, line: &str) -> Event {
        let row = Event::parse_line(line).expect("SETUP: a row of the journal");
        store::open(&self.dir)
            .append_event(&format!("{line}\n"))
            .expect("SETUP: the journal");
        row
    }

    /// The row that a start of `name` writes before its tool runs, with the reference `about`.
    fn start_row(&self, how: Start, name: &str, after: i64, about: &str) -> Event {
        let slot = self.slot(name);
        let seat = DiscardSeat {
            session: "current",
            session_id: SESSION_ID,
            slot: &slot,
            agent: name,
        };
        let action = conversation::action(how);
        let summary = format!("{name} start chose {CONVERSATION}");
        self.append(&effort_journal::line(
            self.time(after),
            &seat,
            action,
            about,
            &summary,
        ))
    }

    fn start(&self, name: &str, after: i64, launch: &str, process: u32) {
        self.start_as(Start::New, name, after, launch, process);
    }

    fn start_as(&self, how: Start, name: &str, after: i64, launch: &str, process: u32) {
        let row = self.start_row(
            how,
            name,
            after,
            &conversation::reference(&Record {
                start: how,
                start_key: format!("{}:{launch}:{process}", self.slot(name)),
                prior: None,
                id: CONVERSATION.to_owned(),
            }),
        );
        let read = conversation::decode(&row);
        assert!(matches!(read, Some(Ok(_))), "SETUP: a start row: {row:?}");
    }

    /// A spawn of `name` writes its certificate, and its tool starts and ends.
    fn birth(&self, name: &str, after: i64, launch: &str) {
        let slot = self.slot(name);
        let seat = birth::Seat {
            name,
            slot: &slot,
            session: SESSION_ID,
            birth: launch,
        };
        let configured = birth::Configured {
            tool: "claude".to_owned(),
            client: None,
            model: None,
            effort: None,
            model_unproved: None,
            effort_unproved: None,
            profile: "p".to_owned(),
        };
        let line = birth::certificate_line(self.time(after), "human", &seat, &configured);
        let row = self.append(line.trim_end());
        let read = birth::decode(&row);
        assert!(
            matches!(read, Some(Ok(birth::Record::Birth(_)))),
            "SETUP: a certificate: {row:?}"
        );
        self.start(name, after + 2, launch, GONE);
    }

    /// The same spawn is over.
    fn spawned(&self, name: &str, after: i64, launch: &str) {
        let row = self.append(&format!(
            r#"{{"ts":"{}","actor":"human","action":"spawn","target":"{name}","summary":"count the files","birth":"{launch}"}}"#,
            self.time(after)
        ));
        let read = birth::decode(&row);
        assert!(
            matches!(read, Some(Ok(birth::Record::SpawnLink { .. }))),
            "SETUP: the last row of a spawn: {row:?}"
        );
    }

    /// One look that begins at `after`, and all agents told dead by then. The clock passes into the
    /// next second during the look.
    fn look(&self, carry: &mut Carry, after: i64) -> String {
        let bytes = std::fs::read(self.dir.join(store::META)).expect("SETUP: the meta");
        let meta = Meta::parse(&String::from_utf8_lossy(&bytes));
        let helper = SendHelper::for_session(&self.dir);
        let cycle = Cycle {
            knobs: Knobs {
                interval_secs: 60,
                quota_aware: false,
                ..Knobs::default()
            },
            meta_dir: &self.dir,
            helper: &helper,
            server: &self.rig.server,
            session: "current",
            goal: None,
            roster: meta.roster().to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: false,
            launch_ids: seat_launches(&bytes),
            started: meta.started_epoch().or_else(|| meta.latest_launch_epoch()),
            settled: None,
        };
        let wall = self.newest + after;
        let clock = CycleClock {
            wall,
            mono: self.began + Duration::from_secs(after.unsigned_abs()),
        };
        let wake = schedwake::Inputs {
            config: None,
            zone: &|| None,
        };
        cycle
            .run_on(
                carry,
                clock,
                &|| wall + 1,
                || {},
                &wake,
                &mut std::io::sink(),
            )
            .expect("a look");
        let mut told: Vec<String> = read_events(&self.dir)
            .into_iter()
            .filter(|row| row.action == "alert" && row.summary.as_deref() == Some(DEAD))
            .filter_map(|row| row.target)
            .collect();
        told.sort();
        told.join(" ")
    }
}

/// P1 to P3, P8, P11 and P12. The newest start is the one of `pending`, whose spawn still runs.
///
/// RED on a620a86d2: nobody is told before the last look.
///
/// Kills: a grace that follows the start of another agent or the own one, a death told in the first
/// look, before a session start has told its reason, a start row of this very second as a proof, one of
/// the second in which this run began as none, a reader that knows only new conversations, a `spawn`
/// row of an earlier worker taken for the one of this spawn, a check that asks each agent for a spawn
/// with its present launch id, and a second notice.
#[test]
fn earlydeath_a_proven_end_is_told_at_the_next_look() {
    let names = ["lead", "first", "older", "moved", "pending", "young"];
    let session = Session::new("early-proven", &names);
    let [first, older, pending] = ["first", "older", "pending"].map(|name| session.launch(name));
    session.start("lead", BEGAN, &session.launch("lead"), GONE);
    session.birth("older", -800, &older);
    session.spawned("older", -790, &older);
    let born = session.earlier("moved");
    session.birth("moved", -780, &born);
    session.spawned("moved", -770, &born);
    session.start_as(
        Start::Resumed,
        "moved",
        -100,
        &session.launch("moved"),
        GONE,
    );
    let retired = session.earlier("pending");
    session.birth("pending", -700, &retired);
    session.spawned("pending", -690, &retired);
    session.birth("first", -20, &first);
    session.spawned("first", -15, &first);
    session.birth("pending", 0, &pending);

    let mut carry = Carry::new();
    let opening = session.look(&mut carry, 10);
    session.start("young", 30, &session.launch("young"), GONE);
    let next = session.look(&mut carry, 30);
    session.spawned("pending", 40, &pending);
    let third = session.look(&mut carry, 60);
    let last = session.look(&mut carry, 150);
    let all = "first lead moved older pending young";
    assert_eq!(
        [opening.as_str(), &next, &third, &last],
        ["", "first lead moved older", all, all]
    );
}

/// P4 to P7, P9 and P13: what the start row does not prove stays as it is today.
///
/// GREEN on a620a86d2.
///
/// Kills: a row of the run before this one, a row of an earlier seat, a process number that another
/// program has now, a program that still runs below the shell, an older row in the place of a damaged
/// or foreign one, the latest time in the place of the last row of the file, silence of the journal as a
/// proof, and another length of the grace.
#[test]
fn earlydeath_an_end_without_a_proof_is_told_after_two_looks_as_today() {
    let names = [
        "resumed",
        "reseated",
        "taken",
        "busy",
        "damaged",
        "foreign",
        "unrecorded",
    ];
    let session = Session::new("early-unproven", &names);
    session.start("resumed", BEGAN - 1, &session.launch("resumed"), GONE);
    session.start("reseated", -800, &session.earlier("reseated"), GONE);
    let another = std::process::id();
    session.start("taken", -800, &session.launch("taken"), another);
    for name in ["busy", "damaged", "foreign"] {
        session.start(name, -800, &session.launch(name), GONE);
    }
    let damaged = session.start_row(Start::New, "damaged", -700, &session.slot("damaged"));
    let read = conversation::decode(&damaged);
    assert!(matches!(read, Some(Err(_))), "SETUP: a damaged row");
    session.start("foreign", -850, &session.earlier("foreign"), GONE);

    let mut carry = Carry::new();
    let looks = [10, 30, 118, 119].map(|after| session.look(&mut carry, after));
    let all = "busy damaged foreign reseated resumed taken unrecorded";
    assert_eq!(looks, ["", "", "", all]);
}

/// P10. The same row proves the end as soon as ae reads the whole journal and the begin of this run.
///
/// RED on a620a86d2: nobody is told in the last look.
///
/// Kills: a proof from a journal whose last row is cut, and the launch times of the agents in the
/// place of the row `started`.
#[test]
fn earlydeath_a_cut_journal_or_an_unknown_begin_proves_no_end() {
    let session = Session::new("early-session", &["lead"]);
    session.start("lead", BEGAN + 20, &session.launch("lead"), GONE);
    let mut carry = Carry::new();
    session.look(&mut carry, 10);

    let journal = session.dir.join(store::EVENTS);
    let whole = std::fs::read_to_string(&journal).expect("SETUP: the journal");
    std::fs::write(&journal, format!("{whole}{{\"ts\":\"20")).expect("SETUP: a cut row");
    session.look(&mut carry, 30);
    // An alert of this look would stand on the line of the cut row, where no reader of rows finds it.
    let cut = std::fs::read_to_string(&journal).expect("SETUP: the journal");
    assert!(!cut.contains(DEAD), "{cut}");
    std::fs::write(&journal, &whole).expect("SETUP: the whole journal");
    let began = session.newest + BEGAN;
    session.meta(&format!("launch_time.main={began}"));
    let unknown = session.look(&mut carry, 40);
    session.meta(&format!("started={began}"));
    let proven = session.look(&mut carry, 50);
    assert_eq!([unknown.as_str(), &proven], ["", "lead"]);
}
