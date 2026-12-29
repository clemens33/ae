//! A tier move's own checks under the lifecycle lock ([`tier_guard`], reached
//! through [`requested_guard`]): the source it read before the lock, the tier
//! the locked record already holds, and the account a tier-only move keeps.

#![allow(
    clippy::disallowed_methods,
    reason = "the fixture owns and removes only its private files"
)]

use super::*;
use crate::meta::Tier;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

const UUID: &str = "d04bc042-f51e-4fea-a814-b8bcac07557e";

struct Root(PathBuf);
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A private root with a global config of two codex profiles and two account
/// directories, `home-a` and `home-b`.
fn root() -> (Root, PathBuf) {
    let owned = Root(std::env::temp_dir().join(format!(
        "ae-tier-guard-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    for dir in ["sessions/check", "home-a", "home-b"] {
        std::fs::create_dir_all(owned.0.join(dir)).expect("a private fixture dir");
    }
    let root = owned.0.canonicalize().expect("a canonical private root");
    std::fs::write(
        root.join("config"),
        "[profiles]\ncodex-a = \"codex --model gpt-a\"\ncodex-b = \"codex --model gpt-b\"\nother = \"opencode\"\n",
    )
    .expect("a private global config");
    (owned, root)
}

/// One move as the guard sees it: the seat runs `from` and `seat_tier` on
/// `home-a` per the locked record; the move read `read_from` before the lock,
/// goes to `to` on account `to_home`, asks `tier`, and was or was not typed.
struct Move<'a> {
    read_from: &'a str,
    seat_tier: Option<&'a str>,
    to: &'a str,
    to_home: &'a str,
    tier: Tier,
    implicit: bool,
}

fn guard(root: &Path, case: &Move<'_>) -> (Result<(), Halt>, String) {
    move_guard(root, case, false, false)
}

fn move_guard(
    root: &Path,
    case: &Move<'_>,
    no_slim: bool,
    slim: bool,
) -> (Result<(), Halt>, String) {
    let slim_row = if slim { "slim.main=on\n" } else { "" };
    let dir = root.join("sessions/check");
    let home_a = root.join("home-a");
    let tier_row = case
        .seat_tier
        .map(|tier| format!("tier.main={tier}\n"))
        .unwrap_or_default();
    let locked = format!(
        "schema=2\nsession=check\nsession_id={UUID}\nconfig={}\norigin={}\nmeta_agent=true\n\
         seat.main=orchestrator\nprofile.main=codex-a\nagent_bin.main=codex\n\
         config_home.main={}\n{tier_row}{slim_row}",
        root.join("config").display(),
        root.display(),
        home_a.display(),
    );
    let mut moving = resolve_profile(&dir, locked.as_bytes(), case.to, "orchestrator")
        .expect("a real destination resolution");
    let to_home = root.join(case.to_home);
    moving.account = Some(Account {
        row: to_home.display().to_string(),
        path: to_home,
        base: None,
    });
    let entry = crate::digest::SessionEntry::new("check", crate::digest::Status::Running);
    let server = ServerId::from_typed_flags("socket", &root.join("unused.sock").to_string_lossy())
        .expect("a private selector");
    let seat = Admitted {
        entry: &entry,
        dir,
        caller: Caller::default(),
        was: "profile 'codex-a'".to_owned(),
        from: case.read_from.to_owned(),
        to: case.to.to_owned(),
        moving,
        from_command: None,
        target: Target {
            agent: "orchestrator".to_owned(),
            slot: "main".to_owned(),
            pane: "%fixture".to_owned(),
            server,
        },
    };
    let flag = match case.tier {
        Tier::Fast => crate::spawn::TIER_FAST,
        Tier::Standard => crate::spawn::TIER_STANDARD,
    };
    let parsed = Parsed {
        no_slim,
        session: "check".to_owned(),
        agent: "orchestrator".to_owned(),
        profile: case.to.to_owned(),
        client: None,
        tier: (!no_slim).then_some((case.tier, flag)),
        implicit: case.implicit,
        stop: StopPolicy::Proven,
        route: Route::Manual,
        bound: None,
        long_limit: None,
        expect: None,
        ended: std::cell::RefCell::default(),
    };
    let ask = Ask {
        root,
        world: None,
        parsed: &parsed,
        now: Timestamp::from_epoch(1_800_000_000),
    };
    let mut err = Vec::new();
    let verdict = requested_guard(&ask, &seat, locked.as_bytes(), &mut err);
    (verdict, String::from_utf8_lossy(&err).into_owned())
}

fn refused(verdict: &Result<(), Halt>) -> bool {
    matches!(verdict, Err(Halt::End(Ended::Refused(CauseClass::Other))))
}

const SAME_PAIR: Move<'static> = Move {
    read_from: "codex-a",
    seat_tier: None,
    to: "codex-a",
    to_home: "home-a",
    tier: Tier::Fast,
    implicit: true,
};

#[test]
fn the_slim_filter_preserves_the_reason_for_an_unapproved_return() {
    let (_owned, root) = root();
    let dir = root.join("sessions/check");
    let bytes = format!(
        "schema=2\nsession=check\nconfig={}\norigin={}\nseat.main=lead\nslim.main=on\n",
        root.join("config").display(),
        root.display()
    );
    let name = "codex-a@carry";
    let Err(why) = moving_named(&dir, bytes.as_bytes(), name, "lead") else {
        panic!("unapproved pair")
    };
    assert!(why.contains("approved"), "{why}");
    assert!(!lacks_slim(&dir, bytes.as_bytes(), name, "lead", "main"));
    assert!(!lacks_slim(
        &dir,
        bytes.as_bytes(),
        "missing",
        "lead",
        "main"
    ));
    assert!(lacks_slim(&dir, bytes.as_bytes(), "other", "lead", "main"));
}

#[test]
fn no_slim_refuses_a_moved_or_already_normal_seat_under_the_lock() {
    let (_owned, root) = root();
    let moved = Move {
        read_from: "codex-b",
        ..SAME_PAIR
    };
    let (result, err) = move_guard(&root, &moved, true, true);
    assert!(
        refused(&result) && err.contains("moved while this reseat waited for the lock"),
        "{err}"
    );
    let (result, err) = move_guard(&root, &SAME_PAIR, true, false);
    assert!(refused(&result) && err.contains("already"), "{err}");
}

#[test]
fn a_tier_move_rechecks_source_tier_and_account_under_the_lock() {
    let (_owned, root) = root();

    // A tier-only move on the seat's own pair and account proceeds.
    let (verdict, err) = guard(&root, &SAME_PAIR);
    assert!(verdict.is_ok(), "same pair, same account, new tier: {err}");
    assert_eq!(err, "");

    // The seat moved between the read and the lock: refused, nothing stopped.
    let (verdict, err) = guard(
        &root,
        &Move {
            read_from: "codex-b",
            ..SAME_PAIR
        },
    );
    assert!(refused(&verdict), "a stale source: {err}");
    assert!(
        err.contains("moved while this reseat waited for the lock")
            && err.contains("no longer runs codex-b"),
        "{err}"
    );

    // A concurrent reseat already landed the same tier on the same pair.
    let (verdict, err) = guard(
        &root,
        &Move {
            seat_tier: Some("fast"),
            ..SAME_PAIR
        },
    );
    assert!(refused(&verdict), "a landed same tier: {err}");
    assert!(err.contains("already runs at the fast tier"), "{err}");

    // The other tier on the same pair still runs in lock order.
    let (verdict, err) = guard(
        &root,
        &Move {
            seat_tier: Some("fast"),
            tier: Tier::Standard,
            ..SAME_PAIR
        },
    );
    assert!(verdict.is_ok(), "another tier: {err}");

    // A damaged locked tier row refuses before anything is stopped.
    let (verdict, err) = guard(
        &root,
        &Move {
            seat_tier: Some("sprint"),
            ..SAME_PAIR
        },
    );
    assert!(refused(&verdict), "a damaged row: {err}");
    assert!(err.starts_with("Error: seat main:"), "{err}");

    // A tier-only move whose profile now selects another account refuses.
    let (verdict, err) = guard(
        &root,
        &Move {
            to_home: "home-b",
            ..SAME_PAIR
        },
    );
    assert!(refused(&verdict), "an implicit account change: {err}");
    assert!(
        err.contains("on another account than the one it records"),
        "{err}"
    );

    // A typed move to another profile and account passes the tier guard.
    let (verdict, err) = guard(
        &root,
        &Move {
            to: "codex-b",
            to_home: "home-b",
            implicit: false,
            ..SAME_PAIR
        },
    );
    assert!(
        verdict.is_ok(),
        "an explicit move to another account: {err}"
    );
    assert_eq!(err, "");
}

/// One `destination` call before anything is stopped: the seat records
/// `profile.main` and, when `client` is set, `client.main`, plus `tier`; the
/// move asks `to` with `tier_flag`, typed or (`implicit`) filled from an
/// earlier read of the record.
fn admit_to(
    root: &Path,
    (recorded, client, tier): (&str, Option<&str>, Option<&str>),
    (to, asked, implicit): (&str, Option<Tier>, bool),
) -> Result<(), String> {
    let client_row = client
        .map(|label| format!("client.main={label}\n"))
        .unwrap_or_default();
    let tier_row = tier
        .map(|tier| format!("tier.main={tier}\n"))
        .unwrap_or_default();
    let text = format!(
        "schema=2\nsession=check\nsession_id={UUID}\nconfig={}\norigin={}\nmeta_agent=true\n\
         seat.main=orchestrator\nprofile.main={recorded}\nagent_bin.main=codex\n\
         {client_row}{tier_row}",
        root.join("config").display(),
        root.display(),
    );
    let meta = crate::meta::Meta::parse(&text);
    let seated = meta
        .roster()
        .iter()
        .find(|row| row.slot == "main")
        .expect("the fixture seat");
    let parsed = Parsed {
        no_slim: false,
        session: "check".to_owned(),
        agent: "orchestrator".to_owned(),
        profile: to.to_owned(),
        client: None,
        tier: asked.map(|tier| match tier {
            Tier::Fast => (tier, crate::spawn::TIER_FAST),
            Tier::Standard => (tier, crate::spawn::TIER_STANDARD),
        }),
        implicit,
        stop: StopPolicy::Proven,
        route: Route::Manual,
        bound: None,
        long_limit: None,
        expect: None,
        ended: std::cell::RefCell::default(),
    };
    destination(
        &root.join("sessions/check"),
        text.as_bytes(),
        &parsed,
        seated,
        recorded,
    )
    .map(|_| ())
}

#[test]
fn destination_refuses_a_moved_pair_and_judges_the_tier_before_any_stop() {
    let (_owned, root) = root();
    std::fs::write(
        root.join("config"),
        "[profiles]\ncodex-a = \"codex --model gpt-a\"\ncodex-b = \"codex --model gpt-b\"\n\
         claude-a = \"claude --model opus\"\n",
    )
    .expect("a private global config");
    let moved = |verdict: &Result<(), String>| {
        verdict
            .as_ref()
            .is_err_and(|why| why.contains("moved while this reseat read it"))
    };
    let fast = Some(Tier::Fast);

    // A tier-only move filled from the record as it still stands proceeds.
    let verdict = admit_to(&root, ("codex-a", None, None), ("codex-a", fast, true));
    assert!(verdict.is_ok(), "{verdict:?}");
    // Only the profile moved since the read: refused.
    let verdict = admit_to(&root, ("codex-b", None, None), ("codex-a", fast, true));
    assert!(moved(&verdict), "{verdict:?}");
    // Only the client moved since the read: refused.
    let verdict = admit_to(
        &root,
        ("codex-a", Some("alt"), None),
        ("codex-a", fast, true),
    );
    assert!(moved(&verdict), "{verdict:?}");
    // A typed move to another profile is a move, not a stale read.
    let verdict = admit_to(&root, ("codex-b", None, None), ("codex-a", fast, false));
    assert!(verdict.is_ok(), "{verdict:?}");

    // The tier the seat already records leaves nothing to move.
    let verdict = admit_to(
        &root,
        ("codex-a", None, Some("fast")),
        ("codex-a", fast, true),
    );
    assert!(
        verdict
            .as_ref()
            .is_err_and(|why| why.contains("already runs profile 'codex-a'")),
        "{verdict:?}"
    );
    // The other tier on the same pair is a move.
    let verdict = admit_to(
        &root,
        ("codex-a", None, Some("fast")),
        ("codex-a", Some(Tier::Standard), true),
    );
    assert!(verdict.is_ok(), "{verdict:?}");
    // No tier flag on the same pair is still nothing to move.
    let verdict = admit_to(&root, ("codex-a", None, None), ("codex-a", None, false));
    assert!(
        verdict
            .as_ref()
            .is_err_and(|why| why.contains("already runs")),
        "{verdict:?}"
    );
    // A tier on a client without a switch refuses before "already runs".
    let verdict = admit_to(&root, ("claude-a", None, None), ("claude-a", fast, true));
    assert!(
        verdict
            .as_ref()
            .is_err_and(|why| why.contains("has no tier switch")),
        "{verdict:?}"
    );
    // A damaged tier row refuses every move before anything is stopped.
    let verdict = admit_to(
        &root,
        ("codex-a", None, Some("sprint")),
        ("codex-b", None, false),
    );
    assert!(
        verdict
            .as_ref()
            .is_err_and(|why| why.starts_with("Error: seat main:")),
        "{verdict:?}"
    );
}

/// The account compare a tier-only move keeps to: an explicit store is its
/// path alone, an implicit one its path together with the HOME that chose it.
#[test]
fn the_same_account_is_the_path_and_for_an_implicit_store_its_base() {
    assert!(same_account("/h", "", Some(("/h", None))));
    assert!(!same_account("/h", "", Some(("/other", None))));
    assert!(!same_account("/h", "", Some(("/h", Some("/base")))));
    assert!(!same_account("/h", "/base", Some(("/h", None))));
    assert!(!same_account("/h", "", None));
    let implicit = "implicit:/h";
    assert!(same_account(
        implicit,
        "/base",
        Some((implicit, Some("/base")))
    ));
    assert!(!same_account(
        implicit,
        "/base",
        Some((implicit, Some("/other")))
    ));
    assert!(!same_account(implicit, "/base", Some((implicit, None))));
    assert!(!same_account(implicit, "", Some((implicit, None))));
    assert!(!same_account(
        implicit,
        "/base",
        Some(("implicit:/x", Some("/base")))
    ));
    assert!(!same_account("relative", "", Some(("relative", None))));
}

/// Does a move keep the conversation, judged under the lock: a tier move onto
/// the pair the seat runs keeps on byte-equal model-less commands; the same
/// commands without a tier, or onto another pair, do not.
#[test]
fn a_locked_tier_move_onto_its_own_pair_keeps_and_nothing_else_does() {
    let (_owned, root) = root();
    std::fs::write(
        root.join("config"),
        "[profiles]\ncodex-plain = \"codex\"\ncodex-other = \"codex\"\n",
    )
    .expect("a private global config");
    let home_a = root.join("home-a");
    let locked = format!(
        "schema=2\nsession=check\nsession_id={UUID}\nconfig={}\norigin={}\nmeta_agent=true\n\
         seat.main=orchestrator\nprofile.main=codex-plain\nagent_bin.main=codex\n\
         config_home.main={}\n",
        root.join("config").display(),
        root.display(),
        home_a.display(),
    );
    let keeps_when = |to: &str, tier: Option<Tier>| {
        let dir = root.join("sessions/check");
        let mut moving = resolve_profile(&dir, locked.as_bytes(), to, "orchestrator")
            .expect("a real destination resolution");
        moving.account = Some(Account {
            row: home_a.display().to_string(),
            path: home_a.clone(),
            base: None,
        });
        let from_command = Some(moving.command.clone());
        let entry = crate::digest::SessionEntry::new("check", crate::digest::Status::Running);
        let server =
            ServerId::from_typed_flags("socket", &root.join("unused.sock").to_string_lossy())
                .expect("a private selector");
        let seat = Admitted {
            entry: &entry,
            dir,
            caller: Caller::default(),
            was: "profile 'codex-plain'".to_owned(),
            from: "codex-plain".to_owned(),
            to: to.to_owned(),
            moving,
            from_command,
            target: Target {
                agent: "orchestrator".to_owned(),
                slot: "main".to_owned(),
                pane: "%fixture".to_owned(),
                server,
            },
        };
        let parsed = Parsed {
            no_slim: false,
            session: "check".to_owned(),
            agent: "orchestrator".to_owned(),
            profile: to.to_owned(),
            client: None,
            tier: tier.map(|tier| (tier, crate::spawn::TIER_FAST)),
            implicit: false,
            stop: StopPolicy::Proven,
            route: Route::Manual,
            bound: None,
            long_limit: None,
            expect: None,
            ended: std::cell::RefCell::default(),
        };
        let ask = Ask {
            root: &root,
            world: None,
            parsed: &parsed,
            now: Timestamp::from_epoch(1_800_000_000),
        };
        locked_keeps(&ask, &seat, locked.as_bytes(), UUID)
    };
    assert!(
        keeps_when("codex-plain", Some(Tier::Fast)),
        "a tier move onto its own pair keeps"
    );
    assert!(
        !keeps_when("codex-plain", None),
        "the same model-less commands without a tier carry"
    );
    assert!(
        !keeps_when("codex-other", Some(Tier::Fast)),
        "a tier move onto another profile carries"
    );
}

/// A tier-only reseat typed on the command line is the command line's own
/// move: the one caller a Busy refusal may name `--stop-unknown` to.
#[test]
fn a_typed_tier_only_reseat_is_the_command_lines_own() {
    for flag in [crate::spawn::TIER_FAST, crate::spawn::TIER_STANDARD] {
        let tail: Vec<String> = ["work", "orchestrator", flag]
            .iter()
            .map(|word| (*word).to_owned())
            .collect();
        let parsed = parse(&tail).expect("a tier-only reseat parses");
        assert!(parsed.implicit, "{flag}");
        assert!(parsed.ended.borrow().cli, "{flag}");
    }
}

/// A tier-only move takes the profile AND client the seat records; a typed
/// `--using` keeps what was typed; a seat the roster does not name, or a
/// session name ae does not accept, leaves the profile empty.
#[test]
fn a_tier_only_move_fills_the_recorded_pair_and_nothing_else() {
    let (_owned, root) = root();
    let dir = crate::inventory::Roots::under(&root)
        .sessions()
        .join("check");
    std::fs::create_dir_all(&dir).expect("the session dir");
    std::fs::write(
        crate::store::open(&dir).meta_path(),
        "schema=2\nsession=check\nseat.main=orchestrator\nprofile.main=codex-a\nclient.main=alt\n\
         seat.worker.0=colead\nprofile.worker.0=codex-b\n",
    )
    .expect("the fixture meta");
    let filled = |words: &[&str]| {
        let tail: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let mut parsed = parse(&tail).expect("a reseat argv");
        recorded_profile(&root, &mut parsed);
        (parsed.profile, parsed.client)
    };
    assert_eq!(
        filled(&["check", "orchestrator", "--fast"]),
        ("codex-a".to_owned(), Some("alt".to_owned()))
    );
    assert_eq!(
        filled(&["check", "colead", "--no-fast"]),
        ("codex-b".to_owned(), None)
    );
    assert_eq!(
        filled(&["check", "orchestrator", "--using", "codex-b", "--fast"]),
        ("codex-b".to_owned(), None)
    );
    assert_eq!(
        filled(&["check", "nobody", "--fast"]),
        (String::new(), None)
    );
    assert_eq!(
        filled(&["../check", "orchestrator", "--fast"]),
        (String::new(), None)
    );
}

/// Both reseat entries refuse an empty argv with the usage and its exit code
/// before anything is read.
#[test]
fn both_reseat_entries_answer_an_empty_argv_with_the_usage() {
    let (_owned, root) = root();
    let now = Timestamp::from_epoch(1_800_000_000);
    for orchestrator in [false, true] {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = if orchestrator {
            run_as_orchestrator(&root, None, &[], now, &mut out, &mut err)
        } else {
            run(&root, None, &[], now, &mut out, &mut err)
        }
        .expect("writes to memory");
        assert_eq!(code, EXIT_USAGE, "orchestrator={orchestrator}");
        assert_eq!(
            String::from_utf8_lossy(&err),
            format!("{RESEAT_USAGE}\n"),
            "orchestrator={orchestrator}"
        );
        assert!(out.is_empty());
    }
}

/// An in-place restart of a seat ae cannot resolve does nothing and says so
/// with `None`: never a started or a failed restart.
#[test]
fn an_in_place_restart_of_an_unknown_seat_is_none() {
    let (_owned, root) = root();
    let dir = root.join("sessions/check");
    let mut err = Vec::new();
    let verdict = restart_in_place(&root, &dir, "check", "nobody", &mut || true, &mut err)
        .expect("writes to memory");
    assert_eq!(verdict, None);
}
