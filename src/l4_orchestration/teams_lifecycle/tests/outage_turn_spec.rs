//! T5b P2 pins the daemon's actual outbound admission, and P1 pins a dead turn.

use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::teams::{Client, Effects, Pumps, Unreadable, Worker, load_settings};
use crate::telegram::inbound::{Origin, Submit, Submitted};
use crate::telegram::routing::{RunningSession, Seat, Target, World};

use super::super::{Timers, daemon::turn};
use super::{BASE_TIME, ScratchDir, plant_settings_files};

struct Empty;

impl World for Empty {
    fn running(&self) -> Vec<RunningSession> {
        Vec::new()
    }
    fn seat(&self) -> Seat {
        Seat::Vacant
    }
}

impl Submit for Empty {
    fn submit(&self, _target: &Target, _text: &str, _origin: &Origin) -> Submitted {
        panic!("no session")
    }
}

impl Effects for Empty {
    fn replayed(&self, _dir: &Path, _session_id: &str, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }
    fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }
    fn quota(&self, _now: i64) -> String {
        String::new()
    }
}

#[test]
fn outbound_due_before_inbound_cycle_never_runs_pump_while_reach_is_open() {
    let scratch = ScratchDir::new("outage-turn");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let state = paths.ae_home.join("teams");
    fs::create_dir(&state).expect("state");
    let settings = load_settings(&paths.config, &paths.home)
        .expect("settings")
        .expect("present");
    let target = state.join("targets").join(settings.binding_digest());
    let mut worker =
        Worker::open(Client::new(settings.clone()), &state, BASE_TIME).expect("worker");
    let mut pumps = Pumps::new(&state, &settings, BASE_TIME - 600).expect("pumps");
    let _ = worker.cycle(BASE_TIME, &Empty, &Empty);
    assert!(worker.sends_held());
    assert!(!target.join("outbound-gen").exists());
    let mut timers = Timers::new(BASE_TIME + 1, Duration::from_mins(1));
    timers.inbound_due = BASE_TIME + 60;
    let _ = turn(
        &mut timers,
        (&mut worker, &mut pumps),
        BASE_TIME + 1,
        (&Empty, &Empty, &paths.config),
        &mut Vec::new(),
    );
    assert!(
        !target.join("outbound-gen").exists(),
        "no outbound pump even when its own timer is due"
    );
}

#[test]
fn turn_does_not_run_outbound_after_worker_dies() {
    let scratch = ScratchDir::new("dead-turn");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let state = paths.ae_home.join("teams");
    fs::create_dir(&state).expect("state");
    let settings = load_settings(&paths.config, &paths.home)
        .expect("settings")
        .expect("present");
    let target = state.join("targets").join(settings.binding_digest());
    let mut worker =
        Worker::open(Client::new(settings.clone()), &state, BASE_TIME).expect("worker");
    let mut pumps = Pumps::new(&state, &settings, BASE_TIME - 600).expect("pumps");
    fs::create_dir(state.join("halt")).expect("make persisted halt unreadable");
    let mut timers = Timers::new(BASE_TIME, Duration::from_mins(1));
    let _ = turn(
        &mut timers,
        (&mut worker, &mut pumps),
        BASE_TIME,
        (&Empty, &Empty, &paths.config),
        &mut Vec::new(),
    );
    assert!(worker.is_dead());
    assert!(
        !target.join("outbound-gen").exists(),
        "dead worker must not advance outbound state"
    );
}
