//! The seat plan [`launch_plan`] resolves from an identity config, tested where the plan
//! lives. The identity v2 fixtures are reused from the config tests.

use super::launch_plan;
use crate::config::tests::{NamedTemp, V2, v2};
use crate::config::{ConfigError, Violation, read_identity, render_violations};

#[test]
fn identity_reads_profiles_roster_and_seats_in_order() {
    let (_f, cfg) = v2(V2);
    assert_eq!(
        cfg.profiles
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>(),
        ["fable5", "gpt56sol", "work"]
    );
    assert_eq!(
        cfg.profile("work"),
        Some("CLAUDE_CONFIG_DIR=$HOME/.claude-work claude --model fable"),
        "a quoted value keeps its inner bytes, $HOME included"
    );
    assert_eq!(
        cfg.roster,
        [
            ("lead".to_owned(), "fable5".to_owned()),
            ("colead".to_owned(), "gpt56sol".to_owned())
        ]
    );
    assert_eq!(cfg.main.as_deref(), Some("lead"));
    assert_eq!(cfg.workers.as_deref(), Some("colead"));
    let plan = launch_plan(&cfg, None, None).expect("launchable");
    assert_eq!(plan.seats.len(), 2);
    assert_eq!(plan.seats[0].slot, "main");
    assert_eq!(plan.seats[0].name, "lead");
    assert_eq!(plan.seats[0].profile, "fable5");
    assert_eq!(plan.seats[0].binary, "claude");
    assert_eq!(plan.seats[0].tool, crate::tool::ToolKind::Claude);
    assert_eq!(plan.seats[1].slot, "worker.0");
    assert_eq!(plan.seats[1].name, "colead");
    assert_eq!(plan.seats[1].tool, crate::tool::ToolKind::Codex);
    assert!(plan.seats[1].command.as_str().starts_with("codex --yolo"));
}

#[test]
fn identity_overlay_is_key_wise_with_local_winning_and_order_kept() {
    let g = NamedTemp::new(
        "g2",
        "[profiles]\na = \"one\"\nb = \"two\"\n[roster]\nlead = a\n[workspace]\nmain = lead\n",
    );
    let l = NamedTemp::new(
        "l2",
        "[profiles]\nb = \"TWO\"\nc = \"three\"\n[roster]\nlead = b\n",
    );
    let cfg = read_identity(Some(g.path()), Some(l.path())).expect("readable");
    assert_eq!(
        cfg.profiles,
        [
            ("a".to_owned(), "one".to_owned()),
            ("b".to_owned(), "TWO".to_owned()),
            ("c".to_owned(), "three".to_owned())
        ],
        "local replaces b in place and appends c"
    );
    assert_eq!(cfg.roster_profile("lead"), Some("b"));
    assert_eq!(cfg.main.as_deref(), Some("lead"), "global's main survives");
    // The same key in BOTH files is an overlay, not a duplicate.
    assert!(launch_plan(&cfg, None, None).is_ok());
}

#[test]
fn identity_plan_collects_every_violation_before_refusing() {
    let text = "[profiles]\ncc = \"claude\"\nbroken = \"'unterminated\"\n\
        [roster]\nlead = cc\nghost = nope\nsleepy = cc\nbad = broken\n\
        [workspace]\nmain = lead\nworkers = lead, ghost, , nobody, x:y, bad\n";
    let (_f, cfg) = v2(text);
    let violations = launch_plan(&cfg, None, None).unwrap_err();
    assert_eq!(
        violations,
        [
            Violation::EmptyWorker { position: 3 },
            // ProfileMissing is checked in the independent roster pass, so
            // it precedes the per-seat violations (colead IMPORTANT-4).
            Violation::ProfileMissing {
                name: "ghost".to_owned(),
                profile: "nope".to_owned()
            },
            Violation::NameTwice {
                seat: "workspace.workers".to_owned(),
                name: "lead".to_owned()
            },
            Violation::NotInRoster {
                seat: "workspace.workers".to_owned(),
                name: "nobody".to_owned()
            },
            Violation::BadName {
                seat: "workspace.workers".to_owned(),
                name: "x:y".to_owned()
            },
            Violation::CommandRefused {
                name: "bad".to_owned(),
                profile: "broken".to_owned(),
                why: crate::launch_cmd::Refusal::UnterminatedQuote,
            },
        ]
    );
    let rendered = render_violations(&violations);
    assert!(rendered.starts_with("Error: the workspace roster is not launchable:\n  - "));
    assert_eq!(rendered.lines().count(), 7);
    assert!(
        rendered.contains("'x:y'. Names must match ^[A-Za-z0-9]"),
        "{rendered}"
    );
    assert!(
        !rendered.contains("sleepy"),
        "an unseated roster row is legal (it is what `use` selects): {rendered}"
    );
    // No main at all.
    let (_f, cfg) =
        v2("[profiles]\ncc = \"claude\"\n[roster]\nlead = cc\n[workspace]\nworkers = lead\n");
    assert_eq!(
        launch_plan(&cfg, None, None).unwrap_err(),
        [Violation::MainMissing]
    );
}

#[test]
fn an_unseated_roster_row_is_legal_but_its_profile_is_still_checked() {
    // Colead IMPORTANT-4 kept its half: the independent pass reports a
    // missing profile on a row nobody seats.
    let (_f, cfg) = v2(
        "[profiles]\ncc = \"claude\"\n[roster]\nlead = cc\nunused = missing\n\
         [workspace]\nmain = lead\n",
    );
    assert_eq!(
        launch_plan(&cfg, None, None).unwrap_err(),
        [Violation::ProfileMissing {
            name: "unused".to_owned(),
            profile: "missing".to_owned()
        }]
    );
    let (_f, cfg) = v2(
        "[profiles]\ncc = \"claude\"\n[roster]\nlead = cc\nspare = cc\n[workspace]\nmain = lead\n",
    );
    let plan = launch_plan(&cfg, None, None).expect("an unseated row is not a violation");
    assert_eq!(plan.seats.len(), 1);
    // And `use spare` seats it as main, displacing lead — the config's own main
    // is then the unseated row, and that is fine too.
    let plan = launch_plan(&cfg, Some("spare"), None).expect("`use` selects the unseated row");
    assert_eq!(plan.seats[0].name, "spare");
    assert_eq!(plan.seats[0].slot, "main");
}

#[test]
fn a_roster_comment_and_an_empty_value_are_not_bad_names() {
    // A commented-out binding (an `=` inside it) is SKIPPED, never a hard
    // config refusal.
    let (_f, cfg) = v2(
        "[profiles]\ncc = \"claude\"\n[roster]\n# old = fable5\nlead = cc\n\
         [workspace]\nmain = lead\n",
    );
    assert!(
        launch_plan(&cfg, None, None).is_ok(),
        "the comment is ignored"
    );
    assert_eq!(cfg.roster_profile("lead"), Some("cc"));
    assert_eq!(cfg.roster_profile("old"), None, "the comment bound nothing");
    // A good key with an EMPTY value binds nothing — the seat then reports
    // NotInRoster, never `invalid agent name 'lead'`.
    let empty = NamedTemp::new(
        "emptyval",
        "[profiles]\ncc = \"claude\"\n[roster]\nlead =\n[workspace]\nmain = lead\n",
    );
    let cfg = read_identity(Some(empty.path()), None).expect("an empty value is not a bad key");
    assert_eq!(cfg.roster_profile("lead"), None);
    assert_eq!(
        launch_plan(&cfg, None, None).unwrap_err(),
        [Violation::NotInRoster {
            seat: "workspace.main".to_owned(),
            name: "lead".to_owned()
        }]
    );
    // An empty value hidden behind a comment (`lead = # note`) is the same.
    let commented = NamedTemp::new(
        "emptycomment",
        "[profiles]\ncc = \"claude\"\n[roster]\nlead = # note\n[workspace]\nmain = lead\n",
    );
    let cfg = read_identity(Some(commented.path()), None).expect("readable");
    assert_eq!(cfg.roster_profile("lead"), None);
    // A genuinely bad KEY still refuses.
    let bad = NamedTemp::new("badname", "[roster]\nno:colons = cc\n");
    assert!(matches!(
        read_identity(Some(bad.path()), None).unwrap_err(),
        ConfigError::RosterKey { key, .. } if key == "no:colons"
    ));
}

#[test]
fn a_prefix_only_profile_is_refused_at_plan_level() {
    // Colead round-2 IMPORTANT-2, at the LaunchPlan level: no Seat with an
    // empty agent_bin ever exists.
    for cmd in ["env", "env -i", "env -u FOO", "env A=1"] {
        let (_f, cfg) = v2(&format!(
            "[profiles]\np = \"{cmd}\"\n[roster]\nlead = p\n[workspace]\nmain = lead\n"
        ));
        assert_eq!(
            launch_plan(&cfg, None, None).unwrap_err(),
            [Violation::CommandRefused {
                name: "lead".to_owned(),
                profile: "p".to_owned(),
                why: crate::launch_cmd::Refusal::NoCommand
            }],
            "{cmd:?}"
        );
    }
}

#[test]
fn a_seat_carries_the_byte_exact_launch_spans_from_one_parse() {
    // Colead IMPORTANT-1: the validated assign/argv spans are transported
    // on the Seat, not reparsed downstream.
    let (_f, cfg) = v2(
        "[profiles]\nwork = \"A=1  B=2 env -u C claude --model\tfable\"\n\
         [roster]\nlead = work\n[workspace]\nmain = lead\n",
    );
    let plan = launch_plan(&cfg, None, None).expect("launchable");
    let seat = &plan.seats[0];
    assert_eq!(seat.assign_span, "A=1  B=2");
    assert_eq!(seat.argv_span, "env -u C claude --model\tfable");
    assert_eq!(seat.binary, "claude", "env prefix peeled by the parse");
    assert_eq!(seat.tool, crate::tool::ToolKind::Claude);
}

#[test]
fn identity_plan_honours_a_use_override_and_no_workers() {
    let (_f, cfg) = v2(V2);
    let plan = launch_plan(&cfg, Some("colead"), None).unwrap_err();
    assert_eq!(
        plan,
        [Violation::NameTwice {
            seat: "workspace.workers".to_owned(),
            name: "colead".to_owned()
        }],
        "`use colead` with colead still a worker: one name, two seats"
    );
    assert_eq!(
        launch_plan(&cfg, Some("cl:lead"), None).unwrap_err()[0],
        Violation::BadName {
            seat: "use".to_owned(),
            name: "cl:lead".to_owned()
        },
        "the v1 spelling is refused with the grammar, not misread"
    );
    let (_f, cfg) =
        v2("[profiles]\ncc = \"claude\"\n[roster]\nsolo = cc\n[workspace]\nmain = solo\n");
    let plan = launch_plan(&cfg, None, None).expect("a workspace with no workers launches");
    assert_eq!(plan.seats.len(), 1);
    let (_f, cfg) = v2(
        "[profiles]\ncc = \"claude\"\n[roster]\nsolo = cc\n[workspace]\nmain = solo\nworkers = \"\"\n",
    );
    assert_eq!(
        launch_plan(&cfg, None, None)
            .expect("an explicitly empty workers list")
            .seats
            .len(),
        1
    );
    // Whitespace around names is not part of them.
    let (_f, cfg) = v2(
        "[profiles]\ncc = \"claude\"\n[roster]\na = cc\nb = cc\n[workspace]\nmain = a\nworkers =  b , \n",
    );
    assert_eq!(
        launch_plan(&cfg, None, None).unwrap_err(),
        [Violation::EmptyWorker { position: 2 }],
        "a trailing comma is an empty seat, not silence"
    );
}

/// `launch_plan` and `roster_name_violations` share the code that finds these, so on a
/// config that binds every seat the two agree to the last violation and its order.
#[test]
fn launch_plan_finds_the_same_name_violations_as_roster_name_violations() {
    for (main, workers) in [
        (Some("cl:"), None),
        (Some("lead"), Some("oc:, a:x")),
        (Some("lead"), Some("a,,b")),
        (Some("lead"), Some("a,b,")),
        (Some("  "), Some("a")),
        (None, Some("a")),
        (Some("lead"), Some("a, lead")),
        (Some("a b"), Some("-x, a, a")),
    ] {
        use std::fmt::Write as _;
        let mut text = String::from(
            "[profiles]\ncc = \"claude\"\n[roster]\nlead = cc\na = cc\nb = cc\n[workspace]\n",
        );
        if let Some(main) = main {
            writeln!(text, "main = \"{main}\"").unwrap();
        }
        if let Some(workers) = workers {
            writeln!(text, "workers = \"{workers}\"").unwrap();
        }
        let (_file, cfg) = v2(&text);
        assert_eq!(
            launch_plan(&cfg, None, None).unwrap_err(),
            crate::config::roster_name_violations(cfg.main.as_deref(), cfg.workers.as_deref()),
            "{main:?} {workers:?}"
        );
    }
}
