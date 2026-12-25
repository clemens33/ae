//! Acceptance of the default without an `auto_reseat` row: the main seat of the
//! orchestrator session moves off a proven usage limit, and nothing else changes.
//! The oracle is the owner's ruling. Each refusal has the written `all` as its
//! control, so an input that could never act proves nothing here.

#![allow(
    clippy::disallowed_methods,
    reason = "one case owns and removes a private config and its two login directories"
)]

use super::{AutoAct, AutoSeat, Cycle, Knobs, QuotaCarry, SendHelper, auto_acts_with};
use crate::autoreseat::leg::{Home, HomeRead};
use crate::autoreseat::{
    DEFAULT_GRACE_SECS, Frame, HEADROOM_ACTION, Ineligible, OrchestratorMove, Pane, RETURN_ACTION,
    Room, Seat, Settings, StartRead, Window, eligible, settings_in,
};
use crate::events::Event;
use crate::meta::{RecordedClient, RecordedConfigHome, RecordedConfigHomeBase, RosterEntry};
use crate::time::Timestamp;

const SESSION: &str = "desk";
const AGENT: &str = "one";
const NOW: i64 = 1_800_000_000;

/// The settings of a readable global config with these `[workspace]` rows and one
/// candidate for the profile `source`.
fn judged(rows: &str) -> Settings {
    settings_in(
        std::path::Path::new("orchdefault-config"),
        &format!("[workspace]\nquota = on\n{rows}\n[auto_reseat]\nsource = target\n"),
    )
}

fn asked(settings: &Settings, orchestrator: bool, slot: &str) -> Result<Vec<String>, Ineligible> {
    let seat = Seat {
        session: SESSION,
        slot,
        agent: AGENT,
        profile: "source",
        orchestrator,
    };
    eligible(settings, &seat).map(<[String]>::to_vec)
}

fn target() -> Result<Vec<String>, Ineligible> {
    Ok(vec!["target".to_owned()])
}

#[test]
fn orchdefault_an_absent_row_moves_the_orchestrator_on_any_model() {
    for (rows, mode, notes) in [
        ("", OrchestratorMove::On, 0),
        ("auto_reseat_orchestrator = on", OrchestratorMove::On, 0),
        (
            "auto_reseat_orchestrator = same-model",
            OrchestratorMove::SameModel,
            0,
        ),
        ("auto_reseat_orchestrator = off", OrchestratorMove::Off, 0),
        (
            "auto_reseat_orchestrator = yes",
            OrchestratorMove::SameModel,
            1,
        ),
        (
            "auto_reseat_orchestrator = on\nauto_reseat_orchestrator = on",
            OrchestratorMove::SameModel,
            1,
        ),
    ] {
        let settings = judged(rows);
        assert_eq!(asked(&settings, true, "main"), target(), "{rows:?}");
        assert_eq!(settings.orchestrator.mode, mode, "{rows:?}");
        assert_eq!(settings.grace_secs, DEFAULT_GRACE_SECS, "{rows:?}");
        assert_eq!(settings.notes.len(), notes, "{:?}", settings.notes);
        assert!(
            settings
                .notes
                .iter()
                .all(|note| note.contains("same-model")),
            "{:?}",
            settings.notes
        );
    }
}

#[test]
fn orchdefault_a_written_switch_reads_as_before() {
    for (rows, notes) in [
        ("auto_reseat = off", 0),
        ("auto_reseat = off\nauto_reseat_orchestrator = on", 0),
        ("auto_reseat = yes", 1),
        ("auto_reseat = yes\nauto_reseat_orchestrator = on", 1),
    ] {
        let settings = judged(rows);
        assert_eq!(
            asked(&settings, true, "main"),
            Err(Ineligible::Off),
            "{rows:?}"
        );
        assert_eq!(settings.notes.len(), notes, "{:?}", settings.notes);
        assert!(
            settings
                .notes
                .iter()
                .all(|note| note.starts_with("auto reseat stays off: ")),
            "{:?}",
            settings.notes
        );
    }
    for (rows, main) in [
        ("auto_reseat = on", Err(Ineligible::Class)),
        ("auto_reseat = all", target()),
    ] {
        let settings = judged(rows);
        assert_eq!(asked(&settings, true, "main"), main, "{rows:?}");
        assert_eq!(
            settings.orchestrator.mode,
            OrchestratorMove::SameModel,
            "{rows:?}"
        );
        assert_eq!(settings.headroom_at, Some(95), "{rows:?}");
    }
}

#[test]
fn orchdefault_no_other_seat_becomes_eligible() {
    let settings = judged("");
    let all = judged("auto_reseat = all");
    for (orchestrator, slot) in [
        (true, "worker.0"),
        (true, "spawned.1"),
        (false, "main"),
        (false, "worker.0"),
        (false, "spawned.1"),
    ] {
        let found = asked(&settings, orchestrator, slot);
        // `Unmapped` is no refusal: the watchdog journals a hold for it.
        assert!(
            matches!(&found, Err(why) if *why != Ineligible::Unmapped),
            "{orchestrator} {slot}: {found:?}"
        );
        if !orchestrator {
            assert_eq!(asked(&all, false, slot), target(), "control: {slot}");
        }
    }
    // A written session list still limits the sessions.
    let named = |session: &str| judged(&format!("auto_reseat_sessions = {session}"));
    assert_eq!(asked(&named(SESSION), true, "main"), target());
    assert_eq!(
        asked(&named("other"), true, "main"),
        Err(Ineligible::Session)
    );
}

fn window(judged: f64) -> Window {
    Window {
        judged,
        critical: judged >= 95.0,
        long: true,
        observed_at: NOW - 30,
        resets_at: None,
        status: crate::quota::Status::Fresh,
        label: "weekly_all 7d".to_owned(),
    }
}

/// An idle seat that is not on its limit and has room.
fn seat(slot: &str) -> AutoSeat {
    AutoSeat {
        slot: slot.to_owned(),
        agent: AGENT.to_owned(),
        profile: "source".to_owned(),
        pane: Pane {
            frame: Frame::Clear,
            human_prompt: false,
            client_input: None,
            login: false,
        },
        limited: false,
        room: Room::Unread,
        derives: false,
        stays: None,
        held_tail: None,
        start: StartRead::default(),
        reset: None,
        wake_landed: None,
        armed: None,
    }
}

fn record(ago: i64, action: &str, summary: &str) -> Event {
    Event::parse_line(&format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"{action}","target":"{AGENT}","summary":"{summary}"}}"#,
        Timestamp::from_epoch(NOW - ago)
    ))
    .expect("a journal row")
}

fn acts(
    settings: &Settings,
    seat: &AutoSeat,
    homes: &[(String, HomeRead)],
    events: &[Event],
    orchestrator: bool,
) -> Vec<AutoAct> {
    auto_acts_with(
        settings,
        (std::slice::from_ref(seat), homes),
        events,
        (SESSION, orchestrator, false),
        NOW,
        &mut Vec::new(),
    )
}

#[test]
fn orchdefault_a_limit_starts_the_move_of_the_orchestrator_alone() {
    let settings = judged("");
    let limited = |slot: &str| AutoSeat {
        limited: true,
        ..seat(slot)
    };
    let grace = i64::try_from(DEFAULT_GRACE_SECS).expect("a small grace");
    let due = [record(grace + 1, "limit", crate::events::LIMIT_USAGE)];
    assert_eq!(
        acts(&settings, &limited("main"), &[], &due, true),
        [AutoAct::Trigger {
            agent: AGENT.to_owned()
        }]
    );
    let early = [record(grace - 60, "limit", crate::events::LIMIT_USAGE)];
    let waits = acts(&settings, &limited("main"), &[], &early, true);
    assert!(waits.is_empty(), "the present grace: {waits:?}");
    for (orchestrator, slot) in [
        (true, "worker.0"),
        (true, "spawned.1"),
        (false, "main"),
        (false, "spawned.1"),
    ] {
        let mut other = limited(slot);
        for profile in ["source", "unmapped"] {
            profile.clone_into(&mut other.profile);
            let found = acts(&settings, &other, &[], &due, orchestrator);
            assert!(
                found.is_empty(),
                "{orchestrator} {slot} {profile}: {found:?}"
            );
        }
    }
}

/// What the step reads: a label, the seat, its way home and its journal.
type Case<'a> = (&'a str, &'a AutoSeat, &'a [(String, HomeRead)], &'a [Event]);

/// Every route that is not a usage limit: a crossed threshold, a start that reads
/// exhausted, a way home, and an episode of each that an earlier config opened.
#[test]
fn orchdefault_neither_headroom_nor_a_return_acts() {
    let crossed = AutoSeat {
        room: Room::Crossed(window(96.0)),
        ..seat("main")
    };
    let urgent = AutoSeat {
        room: Room::Crossed(window(100.0)),
        start: StartRead {
            settled: Some(NOW - 100),
            exhausted: Some(window(100.0)),
            ..StartRead::default()
        },
        ..seat("main")
    };
    let home = [(
        "main".to_owned(),
        HomeRead {
            home: Home {
                origin: "origin".to_owned(),
                newest: Timestamp::from_epoch(NOW - 600),
                ready: Some(window(20.0)),
                flapped: false,
            },
            refusal: None,
        },
    )];
    let pressed = [record(60, HEADROOM_ACTION, "headroom 96% weekly_all 7d")];
    let returning = [record(
        60,
        RETURN_ACTION,
        "return to origin: 20% weekly_all 7d",
    )];
    let knobs = "auto_reseat_grace_secs = 0\nauto_reseat_at = 90\nauto_reseat_lead_at = 60";
    let unset = judged(knobs);
    let all = judged(&format!("auto_reseat = all\n{knobs}"));
    let unmapped = AutoSeat {
        profile: "unmapped".to_owned(),
        ..seat("main")
    };
    let idle = seat("main");
    let cases: [Case<'_>; 8] = [
        ("a crossing", &crossed, &[], &[]),
        ("an open headroom episode", &crossed, &[], &pressed),
        ("an urgent start", &urgent, &[], &[]),
        ("an open urgent episode", &urgent, &[], &pressed),
        ("a way home", &idle, &home, &[]),
        ("an open return", &idle, &home, &returning),
        ("a way home with no row", &unmapped, &home, &[]),
        ("an open return with no row", &unmapped, &home, &returning),
    ];
    for (label, seat, homes, events) in cases {
        let control = acts(&all, seat, homes, events, true);
        assert!(!control.is_empty(), "control: {label}");
        let found = acts(&unset, seat, homes, events, true);
        assert!(found.is_empty(), "{label}: {found:?}");
    }
    // The effort step reads the threshold of this same view.
    for lead_pair in [false, true] {
        assert_eq!(unset.seat_view(lead_pair, "main").headroom_at, None);
    }
}

/// A scratch session directory, removed with the test.
struct Root(std::path::PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// [`forecast_among`] with one possible candidate: `source` has the words `own`, and
/// `other` runs `claude-sonnet-5` with the words `others` on another login.
fn forecast(rows: &str, own: &str, others: &str) -> Option<String> {
    let other = format!("claude-sonnet-5{others}");
    forecast_among(rows, own, &[("other", "home-b", &other, "10")])
}

/// What ae forecasts for the limited orchestrator, whose profile `source` runs
/// `claude-opus-5` with the words `own` on the login `home-a`. `profiles` follow it in
/// the config: a name, a login, the model with its words, and the percent used that the
/// login reads. No `[auto_reseat]` row maps them.
fn forecast_among(rows: &str, own: &str, profiles: &[(&str, &str, &str, &str)]) -> Option<String> {
    let root = Root(std::env::temp_dir().join(format!("ae-orchdefault-{}", std::process::id())));
    std::fs::create_dir_all(root.0.join("home-a")).expect("the seat's login");
    let dir = std::fs::canonicalize(&root.0).expect("canonical scratch");
    let config = dir.join("config");
    let command = |login: &str, words: &str| {
        let home = dir.join(login);
        std::fs::create_dir_all(&home).expect("a login");
        format!(
            "CLAUDE_CONFIG_DIR={} claude --model {words}",
            home.display()
        )
    };
    let mut text = format!(
        "[profiles]\nsource = {}\n",
        command("home-a", &format!("claude-opus-5{own}"))
    );
    let mut groups = Vec::new();
    for (name, login, words, used) in profiles {
        text.push_str(name);
        text.push_str(" = ");
        text.push_str(&command(login, words));
        text.push('\n');
        groups.push(reading(name, &dir.join(login), used));
    }
    text.push_str("[workspace]\nquota = on\n");
    text.push_str(rows);
    text.push('\n');
    std::fs::write(&config, &text).expect("config");
    // The launch record proves the model, so `same-model` refuses the model alone.
    std::fs::write(
        dir.join("meta"),
        format!(
            "session={SESSION}\nconfig={}\nmeta_agent=true\nseat.main={AGENT}\n\
             profile.main=source\nagent_bin.main=claude\nlaunch_id.main=L1\n\
             launched.main=main:L1:42\nlaunched_model.main=claude-opus-5\n\
             launched_effort.main=-\n",
            config.display()
        ),
    )
    .expect("meta");
    let helper = SendHelper::for_session(&dir);
    let server = crate::inventory::ServerId::Ambient;
    let cycle = Cycle {
        knobs: Knobs::default(),
        meta_dir: &dir,
        helper: &helper,
        server: &server,
        session: SESSION,
        goal: None,
        roster: vec![RosterEntry {
            slot: "main".to_owned(),
            name: AGENT.to_owned(),
            profile: Some("source".to_owned()),
            client: RecordedClient::Missing,
            harness_session: None,
            config_home: RecordedConfigHome::Path(dir.join("home-a")),
            config_home_base: RecordedConfigHomeBase::Missing,
            binary: Some("claude".to_owned()),
            work_dir: crate::meta::RecordedWorkDir::Missing,
        }],
        local_config: None,
        lead_pair: false,
        fleet_order: crate::theme::FleetOrder::EMPTY,
        auto: settings_in(&config, &text),
        auto_trust: crate::config::AutoTrust::Off,
        meta_agent: true,
        launch_ids: Vec::new(),
        started: None,
        settled: None,
    };
    let quota = QuotaCarry {
        last_observation: Some(crate::quota::Observation {
            groups,
            rendered: Vec::new(),
            home: None,
            now: NOW,
        }),
        ..QuotaCarry::default()
    };
    cycle.auto_deadline(&quota, &[], ("main", AGENT), NOW)
}

/// The fresh weekly reading of the login `home` that `profile` runs on.
fn reading(profile: &str, home: &std::path::Path, used: &str) -> crate::quota::Group {
    crate::quota::Group {
        profiles: vec![profile.to_owned()],
        tool: crate::tool::ToolKind::Claude,
        home: None,
        source: Some(home.join(".claude.json")),
        clients: Vec::new(),
        rollout: None,
        owner: None,
        rows: vec![crate::quota::Row {
            bucket: "weekly_all".to_owned(),
            qualifier: None,
            window_minutes: Some(10_080),
            used_percent: Some(used.to_owned()),
            resets_at: Some(NOW + 100_000),
            observed_at: Some(NOW - 30),
            status: crate::quota::Status::Fresh,
        }],
        hint: None,
        summary: None,
        policy: crate::quota::Policy::default(),
        notes: Vec::new(),
        plan: None,
    }
}

/// A missing effort flag is a differing effort level, on either side. The same
/// profiles give no move under a written `same-model` or a written `all`.
/// The seat's own model at another level counts on another login only.
#[test]
fn orchdefault_a_missing_effort_flag_still_makes_a_sibling() {
    let moves = |said: &Option<String>| {
        said.as_deref()
            .is_some_and(|line| line.starts_with("ae will move one to other"))
    };
    for (own, others) in [
        ("", " --effort medium"),
        (" --effort high", ""),
        (" --effort high", " --effort medium"),
    ] {
        for (rows, taken) in [
            ("", true),
            ("auto_reseat_orchestrator = on", true),
            ("auto_reseat_orchestrator = same-model", false),
            ("auto_reseat = all\nauto_reseat_orchestrator = on", false),
        ] {
            let said = forecast(rows, own, others);
            assert_eq!(moves(&said), taken, "{rows:?} {own:?} {others:?}: {said:?}");
        }
    }
    // The seat's own model at another effort level: a way out on another login alone.
    for (own, words) in [
        (" --effort high", "claude-opus-5 --effort medium"),
        (" --effort high", "claude-opus-5"),
        ("", "claude-opus-5 --effort medium"),
    ] {
        for (login, taken) in [("home-b", true), ("home-a", false)] {
            let said = forecast_among("", own, &[("other", login, words, "10")]);
            assert_eq!(moves(&said), taken, "{login} {own:?} {words:?}: {said:?}");
        }
    }
    let flagged = forecast("", "", " --effort medium --dangerously-skip-permissions");
    assert!(!moves(&flagged), "a permission flag: {flagged:?}");
}

/// Two destinations may be taken, and the sibling is always listed first. A healthy
/// twin wins, also over a sibling on the seat's own login, which is the smaller step.
/// A critical twin comes after a healthy sibling.
#[test]
fn orchdefault_a_twin_goes_first_and_a_critical_one_last() {
    for (login, twin_used, sibling_used, chosen) in [
        ("home-c", "10", "10", "twin"),
        ("home-a", "10", "10", "twin"),
        ("home-c", "97", "10", "sibling"),
        ("home-c", "97", "97", "twin"),
    ] {
        let sibling = (
            "sibling",
            login,
            "claude-sonnet-5 --effort medium",
            sibling_used,
        );
        let twin = ("twin", "home-b", "claude-opus-5 --effort high", twin_used);
        let said = |profiles: &[_]| forecast_among("", " --effort high", profiles);
        let moves = |line: Option<String>, to: &str| {
            line.is_some_and(|line| line.starts_with(&format!("ae will move one to {to},")))
        };
        // Alone, each may be taken: only the ranking decides between them.
        assert!(moves(said(&[sibling]), "sibling"), "{login} {sibling_used}");
        assert!(moves(said(&[twin]), "twin"), "{twin_used}");
        let both = said(&[sibling, twin]);
        assert!(
            moves(both.clone(), chosen),
            "{login} {twin_used} {sibling_used}: {both:?}"
        );
    }
}
