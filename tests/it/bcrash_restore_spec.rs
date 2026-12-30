//! Acceptance of the report of a restore after a crash (slice `bcrash`): which tools have ended,
//! which seats lost their conversation, and which seats have open requests.
//!
//! The expected lines come from the contract, never from a run. The red test names the line of the
//! base `9e5865630` that makes it fail. The other test pins what must not change.

use super::{Fleet, success};
use crate::deadtool::{self, CODEX, CODEX_SAYS};
use crate::o6ctx_spec::bcrash_context_spec::between;

/// Five seats: a name and a slot.
const LEAD: [&str; 2] = ["lead", "main"];
const BOB: [&str; 2] = ["bob", "worker.0"];
const AMY: [&str; 2] = ["amy", "worker.1"];
const EVE: [&str; 2] = ["eve", "worker.2"];
const DAN: [&str; 2] = ["dan", "spawned.0"];

/// A row of a journal: its action, the number of its request, its sender and its target.
type Row = (&'static str, u32, [&'static str; 2], [&'static str; 2]);

/// The value of one row of the meta of the session.
fn recorded(fleet: &Fleet, session: &str, key: &str) -> String {
    let meta = std::fs::read_to_string(fleet.dir(session).join("meta")).unwrap_or_default();
    let row = meta.lines().find_map(|line| line.strip_prefix(key));
    row.unwrap_or_else(|| panic!("SETUP: no {key} in {meta}"))
        .to_owned()
}

/// Kill the server under the session, whose journal has these rows, and give the report of the
/// next `ae`.
fn restored(fleet: &Fleet, session: &str, journal: &[Row]) -> Vec<String> {
    let uuid = recorded(fleet, session, "session_id=");
    for &(action, n, from, to) in journal {
        ae::store::open(&fleet.dir(session))
            .append_event(&between([session, &uuid], action, n, from, to))
            .unwrap_or_else(|why| panic!("the journal: {why}"));
    }
    fleet.stamp(session, fleet.epoch - 600);
    fleet.beat(session, fleet.epoch - 60);
    fleet.crash();
    let out = fleet.run(&["--no-attach"]);
    success(&out);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| !line.starts_with("ae: attach with: "))
        .map(|line| {
            // The name of the server stands behind the name of the session.
            let head = line.split(" (").next();
            let head = head.filter(|_| line.starts_with("ae: restor"));
            head.unwrap_or(line).to_owned()
        })
        .collect()
}

/// Red at `restore.rs:530`: the report says that the session is restored, and nothing else. lead is
/// a Claude without a transcript. The request to amy has its answer. dan does not start, because
/// its folder is gone, and nobody else reads its request. The tool of eve ends at each start: the
/// start says so on its error output, which a restore drops. eve has a new conversation as well,
/// but a seat that has ended gets one line.
#[test]
fn a_restore_names_what_was_lost_and_who_has_open_requests() {
    let fleet = Fleet::new("bcrash");
    // macOS names a script after its interpreter, so the Claude is perl with that name.
    let (tool, script) = (fleet.scratch.join("claude"), fleet.scratch.join("idle.pl"));
    std::fs::copy("/usr/bin/perl", &tool).unwrap_or_else(|why| panic!("the tool: {why}"));
    crate::warm::perl(&tool);
    let ended = fleet.scratch.join("codex");
    deadtool::ends(&ended, CODEX);
    let config = format!(
        "[profiles]\nidle = \"sleep 600\"\nfake = \"{} {}\"\nends = \"{}\"\n\
         [roster]\nlead = fake\nbob = idle\namy = idle\neve = ends\n\
         [workspace]\nmain = lead\nworkers = bob, amy, eve\nlayout = vertical\n\
         auto_trust = off\nwatchdog = false\nchat = off\n",
        tool.display(),
        script.display(),
        ended.display()
    );
    std::fs::create_dir_all(fleet.scratch.join(".claude"))
        .and_then(|()| std::fs::create_dir(fleet.scratch.join(".codex")))
        .and_then(|()| std::fs::write(&script, "sleep 1 while 1;\n"))
        .and_then(|()| std::fs::write(fleet.home.join("config"), config))
        .unwrap_or_else(|why| panic!("the home of the fleet: {why}"));
    fleet.launch("toy");
    let gone = fleet.scratch.join("gone");
    let dan = format!(
        "seat.spawned.0=dan\nprofile.spawned.0=idle\nagent_bin.spawned.0=sleep\nwork_dir.spawned.0={}\n",
        gone.display()
    );
    let meta = fleet.dir("toy").join("meta");
    std::fs::read_to_string(&meta)
        .and_then(|rows| std::fs::write(&meta, rows + &dan))
        .unwrap_or_else(|why| panic!("the row of dan: {why}"));
    let lost = recorded(&fleet, "toy", "harness_session.main=");
    let report = restored(
        &fleet,
        "toy",
        &[
            ("ask", 1, BOB, LEAD),
            ("ask", 2, LEAD, BOB),
            ("ask", 3, LEAD, AMY),
            ("reply", 3, AMY, LEAD),
            ("ask", 4, AMY, LEAD),
            ("ask", 5, LEAD, DAN),
            ("ask", 6, LEAD, EVE),
        ],
    );
    let lead = format!(
        "Session 'toy': lead start chose a fresh conversation; {} was not resumed (not-found)",
        &lost[..8]
    );
    let eve = format!(
        "ae: seat eve (worker.2) ended at its start: {CODEX_SAYS} — fix it, then run: ae @toy relaunch eve"
    );
    assert_eq!(
        report,
        [
            "ae: restoring toy",
            "ae: restored toy",
            &eve,
            &lead,
            "ae: toy has open requests: lead 2, bob 1, eve 1, dan 1",
        ]
    );
}

/// No seat lost a conversation, and the one request has its answer.
#[test]
fn a_restore_without_a_loss_and_an_open_request_says_what_it_said_before() {
    let fleet = Fleet::new("bcquiet");
    fleet.launch("quiet");
    let report = restored(
        &fleet,
        "quiet",
        &[("ask", 1, BOB, LEAD), ("reply", 1, LEAD, BOB)],
    );
    assert_eq!(report, ["ae: restoring quiet", "ae: restored quiet"]);
}
