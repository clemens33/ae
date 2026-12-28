//! The orchestrator asks for its own reseat. The queued request carries a profile and nothing else,
//! so the way back from the slim form goes to the owner, as `--fast` does.

use super::{DESTINATION, REQUEST, command, fixture, still_source};

/// S12.
#[test]
fn a_queued_reseat_carries_no_way_back_from_slim_and_names_the_owner_command() {
    let seat = fixture("osthin", true);
    for tail in [&["--using", DESTINATION, "--no-slim"][..], &["--no-slim"]] {
        let said = command(&seat, tail);
        let owner = format!(
            "ae reseat {} {} {}",
            seat.rig.session,
            seat.name,
            tail.join(" ")
        );
        assert!(said.2.contains(&owner), "{owner:?}: {said:?}");
        assert!(said.2.contains("Nothing was queued"), "{said:?}");
        assert_eq!(said.0, Some(2), "{said:?}");
        assert!(!seat.rig.dir.join(REQUEST).exists(), "{tail:?}: {said:?}");
        still_source(&seat);
    }
}
