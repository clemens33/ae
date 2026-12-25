//! Charter version pins for the owner instruction sentence, version 14, as a
//! running seat reads it from the effective prompt.

use super::{SEAT_TEMPLATE, charter_version, seat_prompt_charter, seat_prompt_is_current};

const V13_TEMPLATE: &str = include_str!("../../../tests/fixtures/orchestrator/v2026.12.90.config");
const SENTENCE: &str = "One clear owner instruction is enough for every act it names, a push, a merge, a release or a deletion included.";
const RETIRED: &str = "Never relay a pane attestation for an act that needs proof.";

#[test]
fn the_active_orchestrator_template_teaches_the_owner_instruction_charter() {
    assert!(seat_prompt_is_current(SEAT_TEMPLATE));
    assert_eq!(seat_prompt_charter(SEAT_TEMPLATE), 14);
    assert!(SEAT_TEMPLATE.contains(SENTENCE));
    assert!(!SEAT_TEMPLATE.contains(RETIRED));
}

/// Version 14 retires the sentence of version 12, so either of the two holds
/// place 12 in the count. The new sentence alone never credits version 14
/// across another missing predecessor.
#[test]
fn the_new_sentence_stands_in_for_the_retired_one_and_skips_no_other_version() {
    assert_eq!(seat_prompt_charter(V13_TEMPLATE), 13);
    let without = SEAT_TEMPLATE.replace(SENTENCE, "an older sentence");
    assert_ne!(without, SEAT_TEMPLATE);
    assert_eq!(seat_prompt_charter(&without), 11);
    let both = V13_TEMPLATE.replace(RETIRED, &format!("{RETIRED} {SENTENCE}"));
    assert_ne!(both, V13_TEMPLATE);
    assert_eq!(seat_prompt_charter(&both), 14);
    assert_eq!(charter_version(SENTENCE), 1);
}

/// A seat prompt with the new sentence alone is current, and the sentences of
/// the earlier releases keep counting.
#[test]
fn a_prompt_with_the_new_sentence_is_current_and_an_older_one_stays_current() {
    let prompt = |text: &str| format!("[prompt]\ninstructions = {text}\n");
    assert!(seat_prompt_is_current(&prompt(SENTENCE)));
    assert!(seat_prompt_is_current(V13_TEMPLATE));
    assert!(!seat_prompt_is_current(&prompt("old words")));
    assert!(!seat_prompt_is_current(&format!(
        "{}# {SENTENCE}\n",
        prompt("old words")
    )));
}
