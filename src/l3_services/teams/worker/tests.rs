//! Frozen T3 acceptance tests (unit-level): inbound scan, horizon, seen set,
//! ingress ledger, send-intent provenance, holds, routing, failure policy, and
//! cross-revive state.
//!
//! Oracle: the Teams bridge design, slice T3, acceptance tests 1 through 10,
//! 21, 24, the T3 halves of 14, 15, 22, and 23, and the r5 self-filter and
//! provenance-store invariants. All names, keys, URLs and identifiers are
//! synthetic.

#![allow(
    clippy::disallowed_methods,
    reason = "unit acceptance owns private scratch files, inspects state files, and serves loopback HTTP"
)]

use super::Crash;

mod cut_page_spec;
mod fixture;
mod gate_bounds;
mod inbound_spec;
mod outage_spec;
mod phoneboard_spec;
mod routes_failures_spec;
mod scan_spec;
mod self_hold_spec;
mod stale_cap_bounds;
mod stale_growth_spec;
