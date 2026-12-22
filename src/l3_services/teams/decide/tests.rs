//! Frozen T4 acceptance tests (unit-level, DECIDE): AT13 openings, restart,
//! remove/re-add, `~D1`, unexplained board, partial journal, per-key `Waiting`,
//! real-retention trim evidence (E1, E2, per-opening rule, same-second
//! add-remove-add collapse, decreasing timestamps), and told generation /
//! rebaseline / `Worker::open` settlement invariants.
//!
//! Oracle: the Teams bridge design, slice T4, acceptance test 13, plus the
//! gated T4 plan and interface. All names, keys, URLs and identifiers are
//! synthetic.

#![allow(
    clippy::disallowed_methods,
    reason = "unit acceptance owns private scratch files, inspects state files, and serves loopback HTTP"
)]

use super::super::worker::Crash;

mod decide_spec;
mod fixture;
mod stamp_spec;
mod trim_generation_spec;
