//! Frozen T4 acceptance tests (unit-level, outbound): rows (AT12), tagged
//! cursor authority, exact occurrence ownership, retention recovery, ordered
//! skip, T3 barrier, echo rebuild, fail-closed scope, `next_due` observables,
//! generation, rebaseline, and AT19 redaction invariants.
//!
//! Oracle: the Teams bridge design, slice T4, acceptance tests 12, 19 and the
//! T4 halves of 22, plus the gated T4 plan and interface. All names, keys, URLs
//! and identifiers are synthetic.

#![allow(
    clippy::disallowed_methods,
    reason = "unit acceptance owns private scratch files, inspects state files, and serves loopback HTTP"
)]

use super::super::worker::Crash;

mod barrier_echo_scope_spec;
mod fixture;
mod generation_spec;
mod ownership_spec;
mod pass_spec;
mod phoneboard_receipt_spec;
mod post_spec;
mod resolve_cli_spec;
mod resolve_driver;
mod rows_spec;
mod settle_spec;
mod target_spec;
