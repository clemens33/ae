//! Frozen instructions claim acceptance. Registered only with the new store API.

use super::Scratch;
use crate::meta::{
    claim_instructions, instructions_held, instructions_owed, instructions_uncertain,
    instructions_unsettled, land_instructions, release_instructions, set_instructions,
};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const LAUNCH: &str = "launch_id.main=tok\n";

#[test]
fn a_pending_row_is_launch_bound_and_damaged_current_claims_fail_closed() {
    let owed = |rows: &str, wanted| {
        instructions_owed(format!("{LAUNCH}{rows}").as_bytes(), "main", "tok", wanted)
    };
    assert!(owed("", A), "a launch without a stamp is owed");
    assert!(!owed(&format!("instructions_pending.main=tok:{A}\n"), A));
    assert!(owed(&format!("instructions_pending.main=tok:{A}\n"), B));
    assert!(!owed(
        &format!("instructions_pending.main=tok:{A},{B}\n"),
        B
    ));
    assert!(owed(&format!("instructions_pending.main=older:{A}\n"), A));
    assert!(!instructions_uncertain(
        format!("{LAUNCH}instructions_pending.main=older:{A}\n").as_bytes(),
        "main",
        "tok"
    ));
    assert!(owed(&format!("instructions_pending.worker.0=tok:{A}\n"), A));
    assert!(!instructions_owed(LAUNCH.as_bytes(), "main", "older", A));
    assert!(!instructions_owed(b"", "main", "tok", A));
    assert!(!owed("launch_id.main=tok\n", A));
    for (name, rows) in [
        (
            "duplicate row",
            format!("instructions_pending.main=tok:{A}\ninstructions_pending.main=tok:{B}\n"),
        ),
        ("bare claim", "instructions_pending.main\n".to_owned()),
        (
            "valid beside bare claim",
            format!("instructions_pending.main=tok:{A}\ninstructions_pending.main\n"),
        ),
        (
            "CR-ended claim",
            format!("instructions_pending.main=tok:{A}\r\n"),
        ),
        (
            "CR-ended bare claim",
            format!("instructions_pending.main\r\ninstructions_pending.main=tok:{A}\n"),
        ),
        ("empty list", "instructions_pending.main=tok:\n".to_owned()),
        (
            "invalid hex",
            format!("instructions_pending.main=tok:{A},{}g\n", &B[1..]),
        ),
        (
            "short hex",
            format!("instructions_pending.main=tok:{}\n", &A[1..]),
        ),
        (
            "uppercase hex",
            format!("instructions_pending.main=tok:{}\n", A.to_uppercase()),
        ),
        ("empty launch", format!("instructions_pending.main=:{A}\n")),
        (
            "missing separator",
            format!("instructions_pending.main={A}\n"),
        ),
    ] {
        assert!(
            !owed(&rows, C),
            "{name} cannot release a possible prior paste"
        );
        assert!(
            instructions_unsettled(format!("{LAUNCH}{rows}").as_bytes(), "main", "tok", C),
            "{name} must not look clear to the charter fold"
        );
        assert!(instructions_uncertain(
            format!("{LAUNCH}{rows}").as_bytes(),
            "main",
            "tok"
        ));
    }
}

#[test]
fn a_refusal_releases_only_its_claim_and_landing_is_the_only_update_that_stamps() {
    let scratch = Scratch::new("instructions-claim");
    let path = scratch.0.join("meta");
    std::fs::write(&path, format!("{LAUNCH}instructions.main=tok:{C}\n"))
        .expect("a current, previously confirmed launch");
    let read = || std::fs::read(&path).expect("the persisted meta");
    let claim = |value| claim_instructions(&scratch.0, "main", "tok", value, false).expect("claim");
    let release = |value| release_instructions(&scratch.0, "main", "tok", value).expect("release");
    let stamp = |value| land_instructions(&scratch.0, "main", "tok", value, None).expect("stamp");
    let owed = |value| instructions_owed(&read(), "main", "tok", value);
    let held = || instructions_held(&read(), "main", "tok").map(str::to_owned);

    assert!(!owed(C));
    assert!(claim(A));
    assert!(!claim(A), "an outstanding A blocks a duplicate claim");
    assert!(claim(B));
    assert_eq!(
        held().as_deref(),
        Some(C),
        "claiming B cannot confirm an uncertain A"
    );
    release(B);
    assert!(!owed(A), "refusing B cannot forget A");
    assert!(owed(B), "the provably unpasted B is owed again");
    assert!(
        owed(C),
        "return to the confirmed render is owed after another may have landed"
    );
    assert_eq!(held().as_deref(), Some(C));

    assert!(claim(B));
    assert!(stamp(B));
    assert_eq!(held().as_deref(), Some(B));
    assert!(!owed(B));
    assert!(
        owed(A),
        "the confirmed B supersedes all of the earlier uncertainty"
    );
    assert!(claim(A));
    assert!(stamp(A));
    assert!(!owed(A));

    let before = read();
    assert!(!claim_instructions(&scratch.0, "main", "older", C, true).expect("stale claim"));
    assert!(!release_instructions(&scratch.0, "main", "older", A).expect("stale release"));
    assert!(!land_instructions(&scratch.0, "main", "older", C, Some(10)).expect("stale settle"));
    assert_eq!(read(), before);
}

#[test]
fn a_charter_debt_can_claim_a_confirmed_render_once_and_a_new_launch_clears_damaged_claims() {
    let scratch = Scratch::new("instructions-charter");
    let path = scratch.0.join("meta");
    std::fs::write(
        &path,
        format!("{LAUNCH}instructions.main=tok:{A}\ncharter.main=3\ncharter_launch.main=tok\n"),
    )
    .expect("an older charter beside the confirmed render");
    assert!(!claim_instructions(&scratch.0, "main", "tok", A, false).expect("no render debt"));
    assert!(claim_instructions(&scratch.0, "main", "tok", A, true).expect("charter debt"));
    assert!(!claim_instructions(&scratch.0, "main", "tok", A, true).expect("no repeat"));
    assert!(land_instructions(&scratch.0, "main", "tok", A, Some(10)).expect("landed charter"));
    let landed = std::fs::read_to_string(&path).expect("the settled charter rows");
    assert!(landed.lines().any(|line| line == "charter.main=10"));
    assert!(landed.lines().any(|line| line == "charter_launch.main=tok"));
    assert!(!instructions_uncertain(landed.as_bytes(), "main", "tok"));
    assert_eq!(instructions_held(landed.as_bytes(), "main", "tok"), Some(A));

    let next = landed.replace("launch_id.main=tok", "launch_id.main=new");
    std::fs::write(
        &path,
        format!("{next}instructions_pending.main\r\ninstructions_pending.main=tok:{A}\n"),
    )
    .expect("damaged stale claims before recording the new launch");
    assert!(set_instructions(&scratch.0, "main", "new", Some(B)).expect("fresh launch"));
    let fresh = std::fs::read_to_string(&path).expect("the new launch rows");
    assert!(!fresh.contains("instructions_pending.main"));
    assert_eq!(instructions_held(fresh.as_bytes(), "main", "new"), Some(B));
}
