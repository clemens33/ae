//! The outbound pass in the daemon loop: `turn` runs it on the worker's own
//! state when its due time comes, and not before.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::teams::{Client, Effects, Pumps, Unreadable, Worker, load_settings};
use crate::telegram::inbound::{Origin, Submit, Submitted};
use crate::telegram::routing::{RunningSession, Seat, Target, World};

use super::super::Timers;
use super::super::daemon::turn;
use super::timers_halts_spec::FakeGateway;
use super::{BASE_TIME, ScratchDir, plant_settings_files, read_text};

/// A machine with no running session and no seat: the pass has nothing to post.
struct EmptyWorld;

impl World for EmptyWorld {
    fn running(&self) -> Vec<RunningSession> {
        Vec::new()
    }

    fn seat(&self) -> Seat {
        Seat::Vacant
    }
}

struct NoEffects;

impl Submit for NoEffects {
    fn submit(&self, target: &Target, _text: &str, origin: &Origin) -> Submitted {
        Submitted::Sent {
            id: origin.request_id(),
            seat: target.seat.clone().unwrap_or_else(|| "lead".to_owned()),
            note: None,
        }
    }
}

impl Effects for NoEffects {
    fn replayed(&self, _dir: &Path, _session_id: &str, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn quota(&self, _now: i64) -> String {
        "quota: 10%".to_owned()
    }
}

/// The generation files of every target under the bridge state: a pass that
/// ran on a served target makes one.
fn generation_files(state: &Path) -> Vec<PathBuf> {
    let Ok(targets) = fs::read_dir(state.join("targets")) else {
        return Vec::new();
    };
    targets
        .flatten()
        .map(|entry| entry.path().join("outbound-gen"))
        .filter(|path| path.is_file())
        .collect()
}

struct Bridge {
    scratch: ScratchDir,
    state: PathBuf,
    config: PathBuf,
    worker: Worker,
    pumps: Pumps,
}

/// A bridge for tests that run before the inbound cycle is due.
fn bridge(tag: &str) -> Bridge {
    bridge_at(tag, "http://127.0.0.1:9/mcp")
}

/// A bridge state with an opened worker and its pumps at `endpoint`.
fn bridge_at(tag: &str, endpoint: &str) -> Bridge {
    let scratch = ScratchDir::new(tag);
    let paths = plant_settings_files(&scratch.root, endpoint, true);
    let state = paths.ae_home.join("teams");
    fs::create_dir_all(&state).expect("create teams state");
    let settings = load_settings(&paths.config, &paths.home)
        .expect("load settings")
        .expect("teams present");
    let worker =
        Worker::open(Client::new(settings.clone()), &state, BASE_TIME).expect("open worker");
    let pumps = Pumps::new(&state, &settings, BASE_TIME - 600).expect("open pumps");
    Bridge {
        scratch,
        state,
        config: paths.config,
        worker,
        pumps,
    }
}

/// A timers value whose outbound schedule is due at `due` and whose inbound
/// schedule is far off, so only the outbound pass can run.
fn outbound_only(due: i64) -> Timers {
    let mut timers = Timers::new(BASE_TIME, Duration::from_mins(1));
    timers.inbound_due = BASE_TIME + 3_600;
    timers.outbound_due = due;
    timers
}

#[test]
fn a_turn_runs_the_outbound_pass_on_the_worker_when_it_is_due() {
    let mut bridge = bridge("wire-due");
    let mut timers = outbound_only(BASE_TIME);
    assert!(
        generation_files(&bridge.state).is_empty(),
        "nothing ran yet"
    );
    let mut err = Vec::new();

    let wake = turn(
        &mut timers,
        (&mut bridge.worker, &mut bridge.pumps),
        BASE_TIME,
        (&EmptyWorld, &NoEffects, &bridge.config),
        &mut err,
    );

    assert_eq!(
        generation_files(&bridge.state).len(),
        1,
        "the pass ran against the worker's own target"
    );
    assert!(
        (BASE_TIME + 1..=BASE_TIME + 60).contains(&wake),
        "the next wake is within one poll: {wake}"
    );
    assert!(err.is_empty(), "an idle pass says nothing: {err:?}");
}

#[test]
fn a_turn_before_the_outbound_due_time_leaves_the_pass_alone() {
    let mut bridge = bridge("wire-early");
    let mut timers = outbound_only(BASE_TIME + 30);
    let mut err = Vec::new();

    let early = turn(
        &mut timers,
        (&mut bridge.worker, &mut bridge.pumps),
        BASE_TIME,
        (&EmptyWorld, &NoEffects, &bridge.config),
        &mut err,
    );
    assert!(
        generation_files(&bridge.state).is_empty(),
        "not due: no pass"
    );
    assert_eq!(
        early,
        BASE_TIME + 30,
        "the loop wakes at the outbound due time"
    );

    let late = turn(
        &mut timers,
        (&mut bridge.worker, &mut bridge.pumps),
        BASE_TIME + 30,
        (&EmptyWorld, &NoEffects, &bridge.config),
        &mut err,
    );
    assert_eq!(
        generation_files(&bridge.state).len(),
        1,
        "due now: the pass ran"
    );
    assert!(late > BASE_TIME + 30, "the next wake moves on: {late}");
}

/// A machine with one running session that has a lead pair.
struct OneSession(RunningSession);

impl World for OneSession {
    fn running(&self) -> Vec<RunningSession> {
        vec![self.0.clone()]
    }

    fn seat(&self) -> Seat {
        Seat::Vacant
    }
}

#[test]
fn a_notice_of_the_pass_reaches_the_alerts_file_once_while_it_lasts() {
    // These three polls also run the inbound cycle. Keep the gateway reachable
    // so the cursor refusal, rather than an outage, is what the pass observes.
    let gateway = FakeGateway::empty_polls(3);
    let mut bridge = bridge_at("wire-alerts", &gateway.endpoint);
    let dir = bridge.scratch.root.join("sessions").join("alpha");
    fs::create_dir_all(&dir).expect("create session dir");
    // A cursor that is not this bridge's: the session is refused, and said so.
    fs::write(dir.join("teams-outbound.cursor"), "not a cursor\n").expect("plant cursor");
    let world = OneSession(RunningSession {
        name: "alpha".to_owned(),
        dir,
        session_id: "alpha-0001".to_owned(),
        meta_agent: false,
        main: None,
        agents: Vec::new(),
        pair: vec!["lead".to_owned()],
        last_active: None,
    });
    let mut timers = outbound_only(BASE_TIME);
    let mut err = Vec::new();
    let alerts = bridge.state.join("alerts");
    // The first pass settles the target generation, so the later ones read the cursor.
    let _ = turn(
        &mut timers,
        (&mut bridge.worker, &mut bridge.pumps),
        BASE_TIME,
        (&EmptyWorld, &NoEffects, &bridge.config),
        &mut err,
    );

    for now in [BASE_TIME + 60, BASE_TIME + 120, BASE_TIME + 180] {
        let _ = turn(
            &mut timers,
            (&mut bridge.worker, &mut bridge.pumps),
            now,
            (&world, &NoEffects, &bridge.config),
            &mut err,
        );
    }

    let text = read_text(&alerts);
    assert_eq!(
        text.matches("CursorRefused").count(),
        1,
        "told once across three polls: {text}"
    );
    assert!(
        text.contains("alpha"),
        "the alert names the session: {text}"
    );
    let shown = String::from_utf8_lossy(&err);
    assert_eq!(shown.matches("CursorRefused").count(), 1, "pane: {shown}");
}
