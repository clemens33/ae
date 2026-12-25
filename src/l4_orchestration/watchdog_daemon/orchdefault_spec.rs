//! Acceptance of the default without an `auto_reseat` row: the main seat of the
//! orchestrator session moves off a proven usage limit, and nothing else changes.
//! The oracle is the owner's ruling. Each refusal has the written `all` as its
//! control, so an input that could never act proves nothing here.

use super::{AutoAct, AutoSeat, auto_acts_with};
use crate::autoreseat::leg::{Home, HomeRead};
use crate::autoreseat::{
    DEFAULT_GRACE_SECS, Frame, HEADROOM_ACTION, Ineligible, OrchestratorMove, Pane, RETURN_ACTION,
    Room, Seat, Settings, StartRead, Window, eligible, settings_in,
};
use crate::events::Event;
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
