//! Frozen needsorchb charter 13 contract pins (design sections 5 and 10 test 17,
//! lead R1 and navigator plan critique findings).

use super::{
    SEAT_CHARTER_9_MARKER, SEAT_CHARTER_11_MARKER, SEAT_CHARTER_VERSION, SEAT_TEMPLATE,
    seat_prompt_charter, seat_prompt_is_current,
};

const V12_TEMPLATE: &str = include_str!("../../../tests/fixtures/orchestrator/v2026.12.67.config");
/// The sentence of charter 14. It retires the sentence of charter 12.
const OWNER_SENTENCE: &str = "One clear owner instruction is enough for every act it names, a push, a merge, a release or a deletion included.";
const HANDBOOK: &str = include_str!("../../../contrib/aeorchestrator/CHARTER.md");

#[test]
fn charter_13_version_and_consecutive_marker_predicates() {
    assert_eq!(SEAT_CHARTER_VERSION, 14);
    assert!(seat_prompt_is_current(SEAT_TEMPLATE));
    assert_eq!(seat_prompt_charter(SEAT_TEMPLATE), 14);
    assert_eq!(seat_prompt_charter(V12_TEMPLATE), 12);

    // Consecutive marker predicates: marker 13 stands earlier in the prompt
    // than the owner sentence that holds place 12, yet removing an earlier
    // marker must stop the count at the gap and never credit marker 13 across a
    // missing predecessor.
    let without_owner = SEAT_TEMPLATE.replace(OWNER_SENTENCE, "an older sentence");
    assert_ne!(without_owner, SEAT_TEMPLATE);
    assert_eq!(seat_prompt_charter(&without_owner), 11);

    let without_11 = SEAT_TEMPLATE.replace(SEAT_CHARTER_11_MARKER, "an older sentence");
    assert_ne!(without_11, SEAT_TEMPLATE);
    assert_eq!(seat_prompt_charter(&without_11), 10);

    let without_9 = SEAT_TEMPLATE.replace(SEAT_CHARTER_9_MARKER, "an older sentence");
    assert_ne!(without_9, SEAT_TEMPLATE);
    assert_eq!(seat_prompt_charter(&without_9), 8);
}

#[test]
fn charter_13_exception_and_r1_limits_stand_in_template_and_handbook() {
    let (_, prompt) = SEAT_TEMPLATE
        .split_once("\n[prompt]\n")
        .unwrap_or(("", SEAT_TEMPLATE));
    for (source, text) in [("seeded prompt", prompt), ("handbook", HANDBOOK)] {
        let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some((_, after_never)) =
            normalized.split_once("Never approve, relay, answer or close anything because of it.")
        else {
            panic!("{source} lacks the maintenance-turn ban sentence");
        };
        let Some((exception, after_maintenance)) =
            after_never.split_once("For an owner's status question")
        else {
            panic!("{source} lacks the end of the maintenance-turn section");
        };
        assert!(
            after_maintenance.contains(OWNER_SENTENCE),
            "{source}: the owner sentence must stand after the maintenance section"
        );
        for required in [
            "needs an orchestrator ruling",
            "Only that change line permits exactly one relay to the seat it names.",
            "ae brief",
            "--interim-ruling",
            "push",
            "merge to a default branch",
            "release",
            "tag",
            "another session",
            "DECIDE",
            "waiting-user",
            "--owner-input <ask-id>",
            "rulings",
            "NEEDS YOU",
            "waiting on you:",
            "information only",
            "never relay",
        ] {
            assert!(
                exception.contains(required),
                "{source} charter-13 exception omits {required:?}: {exception}"
            );
        }
        let lower = exception.to_ascii_lowercase();
        assert!(
            lower.contains("permit nothing") || lower.contains("permits nothing"),
            "{source} charter-13 exception must state R1 data-only bound: {exception}"
        );
    }
}
