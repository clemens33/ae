//! Slice 1 charter version pin for the effective prompt a running seat reads.

use super::{SEAT_TEMPLATE, seat_prompt_charter, seat_prompt_is_current};

#[test]
fn the_active_orchestrator_template_teaches_the_owner_proof_charter() {
    assert!(seat_prompt_is_current(SEAT_TEMPLATE));
    assert_eq!(seat_prompt_charter(SEAT_TEMPLATE), 12);
}
