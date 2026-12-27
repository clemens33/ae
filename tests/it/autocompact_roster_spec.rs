//! The version 4 roster in the public readers: its last cell is the auto-compact
//! counter of a seat.
//!
//! ORACLE: the requirement, `docs/internals/watchdog.md` and
//! `docs/reference/commands.md`. The cell holds `next`, a number from 0 to 100 or
//! nothing. A seat that is dead, has no pane or is marked `stale`, `unreachable`
//! or `starting` has no counter. A roster with one damaged entry is refused whole,
//! so a healthy entry beside it is not read either. `ae list` shows a counter only
//! while the seat's recorded tool is Claude Code.
//!
//! Text only: no pane, no process.

use ae::digest::{AgentEntry, SessionEntry, Status};
use ae::json::Value;
use ae::time::Timestamp;
use ae::tmux::{WatchPane, parse_picker_agents};

/// The fixed clock of the fuzz target, which is the epoch of its seeds.
const NOW: i64 = 2_000_000_000;

const COUNTERS: &str = include_str!("../../fuzz/seeds/picker_agents/v4-counters");
const INVALID: &str = include_str!("../../fuzz/seeds/picker_agents/v4-invalid-counter");

/// The recorded tool of the seat `lead` when it is Claude Code.
const CLAUDE: &str = "agent_bin.main=claude\n";

/// One version 4 entry whose client is known and whose model is not.
fn seat(name: &str, state: &str, pane: &str, counter: &str) -> String {
    format!("{name}:p:{state}:{pane}:claude:::::{counter}")
}

fn roster(seats: &[&str]) -> String {
    format!("v4;{NOW};60;{}", seats.join(";"))
}

/// The seats a picker reads from `fact`. No seat at all is a refused roster: a
/// valid one always has a seat.
fn names(fact: &str) -> Vec<String> {
    parse_picker_agents(fact, NOW)
        .unwrap_or_default()
        .into_iter()
        .map(|agent| agent.name)
        .collect()
}

/// `fact` as version 3 spells the same roster: every entry without its last cell.
fn as_v3(fact: &str) -> String {
    let mut parts: Vec<&str> = fact.split(';').collect();
    parts[0] = "v3";
    for entry in &mut parts[3..] {
        let whole = *entry;
        *entry = whole.rsplit_once(':').map_or(whole, |(kept, _)| kept);
    }
    parts.join(";")
}

fn pane(id: &str, slot: &str) -> WatchPane {
    WatchPane {
        pane_id: id.to_owned(),
        slot: Some(slot.to_owned()),
        agent: None,
        current_command: String::new(),
        pane_pid: None,
        observed: String::new(),
        window: None,
    }
}

/// `ae list` joins `fact` and shows this client and this counter for the seat
/// `name`, in its table row and in its JSON entry. `tool` is the recorded tool
/// row of the seat `lead`; the seat `peer` always runs Claude Code.
#[track_caller]
fn assert_listed(fact: &str, tool: &str, name: &str, client: &str, counter: Option<&str>) {
    let meta = ae::meta::Meta::parse(&format!(
        "seat.main=lead\nprofile.main=p\n{tool}\
         seat.worker.0=peer\nprofile.worker.0=p\nagent_bin.worker.0=claude\n"
    ));
    let mut entry = SessionEntry::new("spec", Status::Running);
    entry.agents = meta
        .roster()
        .iter()
        .map(|recorded| AgentEntry {
            reference: recorded.name.clone(),
            name: recorded.name.clone(),
            alias: "p".to_owned(),
            alive: Some(true),
            ..AgentEntry::default()
        })
        .collect();
    let panes = [pane("%3", "main"), pane("%4", "worker.0")];
    let now = Timestamp::from_epoch(NOW);
    ae::session::enrich_list_json(&mut entry, meta.roster(), Some(fact), Some(&panes), now);

    let digest = entry.to_json();
    let Some(Value::Arr(agents)) = digest.get("agents") else {
        panic!("agents[] missing: {}", digest.render());
    };
    let agent = agents
        .iter()
        .find(|agent| agent.get_str("name") == Some(name))
        .unwrap_or_else(|| panic!("{name} missing: {}", digest.render()));
    assert_eq!(agent.get_str("client"), Some(client), "{name} in {fact}");
    // An absent member, never `null`, is silence.
    let member = agent.get("auto_compact").map(Value::render);
    let want = counter.map(|words| format!("\"{words}\""));
    assert_eq!(member, want, "{name} in {fact}");

    let table = ae::listing::table_at(&[&entry], now);
    let line = table
        .lines()
        .find(|line| line.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no row of {name}:\n{table}"));
    let shown = counter.map_or_else(
        || !line.contains("auto-compact"),
        |words| line.contains(&format!(" {words}")),
    );
    assert!(shown, "{name}, want {counter:?}: {line}");
}

#[test]
fn autocompact_roster_seeds_reach_the_counter_cell() {
    let cells = |seed: &str| -> Vec<String> {
        let entries = seed.split(';').skip(3);
        entries
            .map(|entry| entry.rsplit(':').next().unwrap_or_default().to_owned())
            .collect()
    };
    assert!(COUNTERS.starts_with("v4;") && INVALID.starts_with("v4;"));
    assert_eq!(cells(COUNTERS), ["0", "next", ""]);
    assert_eq!(cells(INVALID), ["101"]);

    // A picker reads the same seats as from the version 3 roster.
    assert_eq!(names(COUNTERS), ["lead", "peer", "other"]);
    assert_eq!(
        parse_picker_agents(COUNTERS, NOW),
        parse_picker_agents(&as_v3(COUNTERS), NOW)
    );

    // The number is the only fault of the other seed, and a healthy entry beside
    // it does not save the roster.
    let beside = format!("{INVALID};{}", seat("peer", "idle", "%4", "9"));
    assert!(names(INVALID).is_empty(), "{INVALID}");
    assert!(names(&beside).is_empty(), "{beside}");
    let repaired = beside.replace(":101", ":100");
    assert_eq!(names(&repaired), ["lead", "peer"], "{repaired}");
}

#[test]
fn autocompact_roster_a_counter_without_a_live_seat_refuses_every_entry() {
    let nine = Some("9% until auto-compact");
    let peer = seat("peer", "idle", "%4", "9");
    for (state, id) in [
        ("dead", "%3"),
        ("dead", ""),
        ("stale", "%3"),
        ("unreachable", "%3"),
        ("starting", "%3"),
        ("idle", ""),
    ] {
        // Without a counter the entry is valid, and both readers see its peer.
        let valid = roster(&[&seat("lead", state, id, ""), &peer]);
        assert_eq!(names(&valid), ["lead", "peer"], "{valid}");
        assert_listed(&valid, CLAUDE, "peer", "claude", nine);

        // With one the whole roster goes, whichever entry comes first.
        for counter in ["0", "9", "next"] {
            let broken = seat("lead", state, id, counter);
            for fact in [roster(&[&broken, &peer]), roster(&[&peer, &broken])] {
                assert!(names(&fact).is_empty(), "read in part: {fact}");
                assert_listed(&fact, CLAUDE, "peer", "unknown", None);
            }
        }
    }

    // Every other state word can stand beside a counter.
    for state in [
        "working",
        "sweeping",
        "idle",
        "done",
        "waiting-user",
        "waiting-agent",
        "blocked",
        "throttled",
        "limit",
        "prompt",
        "login",
        "wedged",
    ] {
        let fact = roster(&[&seat("lead", state, "%3", "9"), &peer]);
        assert_eq!(names(&fact), ["lead", "peer"], "{fact}");
        assert_listed(&fact, CLAUDE, "lead", "claude", nine);
    }
}

#[test]
fn autocompact_roster_a_counter_shows_only_while_the_recorded_tool_is_claude() {
    let lead = seat("lead", "idle", "%3", "9");
    let peer = seat("peer", "idle", "%4", "next");
    let fact = roster(&[&lead, &peer]);
    // The watchdog read the counter, then the record of the seat changed.
    for (tool, counter) in [
        (CLAUDE, Some("9% until auto-compact")),
        ("agent_bin.main=codex\n", None),
        ("", None),
    ] {
        // The client still joins, so the tool alone is the reason for silence.
        assert_listed(&fact, tool, "lead", "claude", counter);
        assert_listed(&fact, tool, "peer", "claude", Some("auto-compact next"));
    }
}
