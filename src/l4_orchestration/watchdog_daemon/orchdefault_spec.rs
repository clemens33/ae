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

fn target() -> Vec<String> {
    vec!["target".to_owned()]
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
        assert_eq!(asked(&settings, true, "main"), Ok(target()), "{rows:?}");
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
        ("auto_reseat = all", Ok(target())),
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
            assert_eq!(asked(&all, false, slot), Ok(target()), "control: {slot}");
        }
    }
    // A written session list still limits the sessions.
    let named = |session: &str| judged(&format!("auto_reseat_sessions = {session}"));
    assert_eq!(asked(&named(SESSION), true, "main"), Ok(target()));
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

/// [`forecast_with`] where every login is a client that `account_copy` lists.
fn forecast_among(rows: &str, own: &str, profiles: &[Profile<'_>]) -> Option<String> {
    forecast_with(&Plan {
        rows,
        own,
        profiles,
        ..LISTED
    })
}

/// A name, a login, the model with its words, and the percent used that the login reads.
type Profile<'a> = (&'a str, &'a str, &'a str, &'a str);

/// One config and one seat to forecast for.
#[derive(Clone, Copy)]
struct Plan<'a> {
    /// Further `[workspace]` rows.
    rows: &'a str,
    /// The words of the seat's own profile after its model.
    own: &'a str,
    /// The profiles that follow the seat's own.
    profiles: &'a [Profile<'a>],
    /// The `account_copy` row, if any.
    copy: Option<&'a str>,
    /// The `[clients]` rows: a name and its login.
    clients: &'a [(&'a str, &'a str)],
    /// The one `[auto_reseat]` row, if any.
    map: Option<&'a str>,
    /// The seat records the login that it runs on.
    recorded: bool,
    /// The seat's slot: `main` is the orchestrator, any other an ordinary seat.
    slot: &'a str,
}

const LISTED: Plan<'static> = Plan {
    rows: "",
    own: " --effort high",
    profiles: &[],
    copy: Some("login-a, login-b, login-c"),
    clients: &[
        ("login-a", "home-a"),
        ("login-b", "home-b"),
        ("login-c", "home-c"),
    ],
    map: None,
    recorded: true,
    slot: "main",
};

/// The global config of `plan` with its logins under `dir`, and what each login reads.
fn written(dir: &std::path::Path, plan: &Plan<'_>) -> (String, Vec<crate::quota::Group>) {
    use std::fmt::Write as _;

    let home = |login: &str| {
        let home = dir.join(login);
        std::fs::create_dir_all(&home).expect("a login");
        home
    };
    let mut text = String::from("[clients]\n");
    for (name, login) in plan.clients {
        writeln!(
            text,
            "{name} = claude config_home={}",
            home(login).display()
        )
        .expect("a client");
    }
    text.push_str("[profiles]\n");
    let own = format!("claude-opus-5{}", plan.own);
    let mut groups = Vec::new();
    for (name, login, words, used) in
        std::iter::once(&("source", "home-a", own.as_str(), "")).chain(plan.profiles)
    {
        let home = home(login);
        writeln!(
            text,
            "{name} = CLAUDE_CONFIG_DIR={} claude --model {words}",
            home.display()
        )
        .expect("a profile");
        if !used.is_empty() {
            groups.push(reading(name, &home, used));
        }
    }
    writeln!(text, "[workspace]\nquota = on\n{}", plan.rows).expect("the workspace");
    if let Some(copy) = plan.copy {
        writeln!(text, "account_copy = {copy}").expect("the allow-list");
    }
    if let Some(map) = plan.map {
        writeln!(text, "[auto_reseat]\n{map}").expect("the map");
    }
    (text, groups)
}

/// What ae forecasts for the limited seat, whose profile `source` runs
/// `claude-opus-5` on the login `home-a`.
fn forecast_with(plan: &Plan<'_>) -> Option<String> {
    let root = Root(std::env::temp_dir().join(format!("ae-orchdefault-{}", std::process::id())));
    std::fs::create_dir_all(&root.0).expect("scratch");
    let dir = std::fs::canonicalize(&root.0).expect("canonical scratch");
    let config = dir.join("config");
    let (text, groups) = written(&dir, plan);
    std::fs::write(&config, &text).expect("config");
    // The launch record proves the model, so `same-model` refuses the model alone.
    let slot = plan.slot;
    let orchestrator = slot == "main";
    std::fs::write(
        dir.join("meta"),
        format!(
            "session={SESSION}\nconfig={}\n{}seat.{slot}={AGENT}\n\
             profile.{slot}=source\nagent_bin.{slot}=claude\nlaunch_id.{slot}=L1\n\
             launched.{slot}={slot}:L1:42\nlaunched_model.{slot}=claude-opus-5\n\
             launched_effort.{slot}=-\n",
            config.display(),
            if orchestrator {
                "meta_agent=true\n"
            } else {
                ""
            },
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
            slot: slot.to_owned(),
            name: AGENT.to_owned(),
            profile: Some("source".to_owned()),
            client: RecordedClient::Missing,
            harness_session: None,
            config_home: if plan.recorded {
                RecordedConfigHome::Path(dir.join("home-a"))
            } else {
                RecordedConfigHome::Missing
            },
            config_home_base: RecordedConfigHomeBase::Missing,
            binary: Some("claude".to_owned()),
            work_dir: crate::meta::RecordedWorkDir::Missing,
        }],
        local_config: None,
        lead_pair: false,
        fleet_order: crate::theme::FleetOrder::EMPTY,
        auto: settings_in(&config, &text),
        auto_trust: crate::config::AutoTrust::Off,
        meta_agent: orchestrator,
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
    cycle.auto_deadline(&quota, &[], (slot, AGENT), NOW)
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

/// The forecast names `name`, with its kinship after a comma when ae derived it.
fn moves_to(said: Option<&String>, name: &str) -> bool {
    said.and_then(|line| line.strip_prefix("ae will move one to "))
        .and_then(|line| line.strip_prefix(name))
        .is_some_and(|rest| rest.starts_with([',', ' ']))
}

const TWIN: Profile<'static> = ("twin", "home-b", "claude-opus-5 --effort high", "10");
const SIBLING: Profile<'static> = ("sibling", "home-b", "claude-sonnet-5 --effort medium", "10");
/// The same sibling on the seat's own login.
const NEAR: Profile<'static> = ("near", "home-a", "claude-sonnet-5 --effort medium", "10");

/// Without an `auto_reseat` row a derived profile on another login counts only when
/// `account_copy` lists the client of both logins, whatever the orchestrator row says.
#[test]
fn defaultlogin_a_derived_profile_crosses_only_between_two_listed_clients() {
    for (copy, taken) in [
        (None, false),
        (Some(""), false),
        (Some("login-a"), false),
        (Some("login-b"), false),
        (Some("login-a, login-c"), false),
        // Keyed twice: no consent, although the last row lists both.
        (Some("login-a\naccount_copy = login-a, login-b"), false),
        (Some("login-b, login-a"), true),
    ] {
        for profile in [TWIN, SIBLING] {
            for rows in ["", "auto_reseat_orchestrator = on"] {
                let profiles = [profile];
                let said = forecast_with(&Plan {
                    rows,
                    profiles: &profiles,
                    copy,
                    ..LISTED
                });
                assert_eq!(
                    moves_to(said.as_ref(), profile.0),
                    taken,
                    "{copy:?} {rows:?} {}: {said:?}",
                    profile.0
                );
            }
        }
        let said = forecast_with(&Plan {
            rows: "auto_reseat_orchestrator = same-model",
            profiles: &[TWIN],
            copy,
            ..LISTED
        });
        assert_eq!(moves_to(said.as_ref(), "twin"), taken, "{copy:?}: {said:?}");
    }
}

/// The names in `account_copy` prove nothing about a login that no client declares,
/// that two clients declare, or that the seat does not record.
#[test]
fn defaultlogin_an_unproven_login_counts_as_another_one() {
    let own = ("login-a", "home-a");
    let other = ("login-b", "home-b");
    let spare = ("login-c", "home-a");
    for (label, clients, taken) in [
        ("both declared", &[own, other][..], true),
        ("no client", &[], false),
        ("the target undeclared", &[own], false),
        ("the source undeclared", &[other], false),
        ("the source declared twice", &[own, other, spare], false),
    ] {
        let said = forecast_with(&Plan {
            profiles: &[TWIN],
            clients,
            ..LISTED
        });
        assert_eq!(moves_to(said.as_ref(), "twin"), taken, "{label}: {said:?}");
    }
    // The seat records no login: even a profile on `home-a` may be another one.
    for (recorded, taken) in [(true, true), (false, false)] {
        let said = forecast_with(&Plan {
            profiles: &[NEAR],
            recorded,
            ..LISTED
        });
        assert_eq!(
            moves_to(said.as_ref(), "near"),
            taken,
            "{recorded}: {said:?}"
        );
    }
}

/// The rule takes the crossing alone away: a profile on the seat's own login, one that
/// the owner's map names, and every written `auto_reseat` need no `account_copy`.
#[test]
fn defaultlogin_every_other_way_out_stays_open() {
    let nothing = Plan {
        copy: None,
        clients: &[],
        ..LISTED
    };
    let near = forecast_with(&Plan {
        profiles: &[TWIN, NEAR],
        ..nothing
    });
    assert!(moves_to(near.as_ref(), "near"), "its own login: {near:?}");
    let mapped = forecast_with(&Plan {
        profiles: &[SIBLING],
        map: Some("source = sibling"),
        ..nothing
    });
    assert!(
        moves_to(mapped.as_ref(), "sibling"),
        "a map row: {mapped:?}"
    );
    // A written `on` moves no orchestrator, so its control is an ordinary seat.
    for (rows, slot) in [
        ("auto_reseat = all", "main"),
        ("auto_reseat = all", "spawned.0"),
        ("auto_reseat = on", "spawned.0"),
    ] {
        let said = forecast_with(&Plan {
            rows,
            profiles: &[TWIN],
            slot,
            ..nothing
        });
        assert!(moves_to(said.as_ref(), "twin"), "{rows} {slot}: {said:?}");
    }
    // A map row speaks for the profile that it names and for no derived one.
    let spent = ("spent", "home-c", "claude-opus-5 --effort high", "100");
    for (copy, taken) in [(LISTED.copy, true), (None, false)] {
        let said = forecast_with(&Plan {
            profiles: &[spent, TWIN],
            copy,
            map: Some("source = spent"),
            ..LISTED
        });
        assert_eq!(moves_to(said.as_ref(), "twin"), taken, "{copy:?}: {said:?}");
    }
}
