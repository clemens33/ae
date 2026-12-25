//! Delivery PROVENANCE — the first-line markers ae stamps on the turns it
//! injects.
//!
//! The invariant: every turn ae itself puts into an agent's input carries a
//! machine-readable marker on its FIRST line. A marker identifies the route.
//! Direct chat uses `msg` from `human:chat`. A relay uses `msg` from
//! `ae/orchestrator`, as do the dispatcher's direct messages. An older relay
//! can use the chat marker. The owner rules in `render/core.txt` apply to
//! instructions on all these routes and to words typed directly in a pane.
//!
//! EMISSION and PRESENTATION are different facts, and only the first is this
//! module's. ae emits the marker on line 1 of every turn it injects; a
//! paste-driven harness may then PRESENT a multi-line turn to the model inside
//! a `<pasted_content …>` block that opens on the turn's first non-blank line
//! (sometimes after blank lines), putting the marker on a later line. CORE
//! teaches the MODEL to read a wrapper's first inner line. AUTHORITY callers
//! pass the turn's line 1 and nothing else. The one DISPLAY exception grants no
//! provenance: `ae board`'s central filter asks [`is_ae_turn`] about a first
//! inner line only after the whole body matched the measured Claude wrapper
//! shape ([`crate::board::claude::is_wrapped_ae_turn`], #171), hiding and
//! counting that row with the other hidden turns.
//!
//! This is the ONE owner of the spellings and of the first-line renderer.
//! Every emission site calls it; no site spells a marker by hand. The verbs are
//! DISTINCT on purpose: the peer envelope already does double duty (provenance
//! and "peer data, weigh it"), and a brief or ae's own launch context must not
//! read as a colleague's suggestion. Emission and the vocabulary `CORE`
//! describes ship together, and the enumeration test in `render.rs` holds the
//! two sets equal — [`VERBS`] is the set the owner can emit.

/// The peer-message verb: `send`, `ask`, `review` and `reply` bodies. Its
/// spelling is frozen byte-for-byte — every live agent already knows it.
pub const MSG: &str = "msg";

/// ae's own launch / workspace-context turn. BINDING: ae is speaking.
pub const CTX: &str = "ctx";

/// A spawner's task contract, pasted into the fresh seat it starts — or folded
/// into its launch turn where the context already rides one.
pub const BRIEF: &str = "brief";

/// A control action, delivered by `interrupt`.
pub const INTERRUPT: &str = "interrupt";

/// Every verb ae can emit — nothing more, nothing less. `CORE` must describe
/// exactly this set.
pub const VERBS: [&str; 4] = [MSG, CTX, BRIEF, INTERRUPT];

/// The peer marker's opening bytes, through the space before the actor. For
/// readers that must RECOGNIZE (never emit) the marker.
pub const PEER_PREFIX: &str = "⟦ae:msg from ";

/// The brief marker's opening bytes, through the space before the actor.
pub const BRIEF_PREFIX: &str = "⟦ae:brief from ";

/// The interrupt marker's opening bytes, through the space before the actor.
pub const INTERRUPT_PREFIX: &str = "⟦ae:interrupt from ";

/// The scheduled wake's row tag as it begins, through the space before the row.
pub const WAKE_PREFIX: &str = "⟦ae:wake ";

/// The peer marker as it begins when there is no actor to cut after — the
/// notice parser's no-anchor fallback.
pub const PEER_HEAD: &str = "⟦ae:msg from";

/// A peer message's marker: `⟦ae:msg from <actor>⟧`.
#[must_use]
pub fn peer(actor: &str) -> String {
    format!("⟦ae:{MSG} from {actor}⟧")
}

/// ae's own context marker: `⟦ae:ctx⟧`.
#[must_use]
pub fn ctx() -> String {
    format!("⟦ae:{CTX}⟧")
}

/// A task contract's marker: `⟦ae:brief from <actor>⟧`.
#[must_use]
pub fn brief(actor: &str) -> String {
    format!("⟦ae:{BRIEF} from {actor}⟧")
}

/// A control action's marker: `⟦ae:interrupt from <actor>⟧`.
#[must_use]
pub fn interrupt(actor: &str) -> String {
    format!("⟦ae:{INTERRUPT} from {actor}⟧")
}

/// The scheduled wake's row tag: `⟦ae:wake <row>⟧`. NOT a verb and never a first
/// line: it is a BODY line, the first line of the body of a watchdog peer turn
/// ([`peer`]), right before the owner's prompt. CORE's first-line rule is untouched:
/// the turn's provenance is its `msg` envelope, and a nested marker grants nothing;
/// the orchestrator charter teaches the tag inside a watchdog peer turn only.
#[must_use]
pub fn wake(row: &str) -> String {
    format!("{WAKE_PREFIX}{row}⟧")
}

/// THE first-line renderer: `marker` on line 1, `body` under it. A marker the
/// body itself contains stays prose — only line 1 carries provenance.
#[must_use]
pub fn first_line(marker: &str, body: &str) -> String {
    format!("{marker}\n{body}")
}

/// THE ae-turn recognizer: true iff the line it is handed carries one of this
/// owner's own spellings. AUTHORITY callers hand it the turn's line 1 and
/// nothing else — a marker pasted into the body is prose that must not reach this
/// function. `relay` is a marked chat ask since v2026.10.142 and matches; before it
/// shipped a relay was bare. The guided compaction dispatch stays bare by design (a
/// slash command must start with `/`): `ToolKind::is_guided_dispatch` owns it. The one
/// DISPLAY caller hands it a first inner line only after the whole body
/// matched the measured Claude wrapper shape (#171): hiding, never authority.
#[must_use]
pub fn is_ae_turn(first_line: &str) -> bool {
    first_line.starts_with(PEER_PREFIX)
        || first_line.starts_with(BRIEF_PREFIX)
        || first_line.starts_with(INTERRUPT_PREFIX)
        || first_line == ctx().as_str()
}

#[cfg(test)]
mod tests {
    use super::{
        BRIEF_PREFIX, PEER_HEAD, PEER_PREFIX, VERBS, brief, ctx, first_line, interrupt, is_ae_turn,
        peer,
    };

    #[test]
    fn the_peer_envelope_is_byte_identical_to_what_live_agents_know() {
        assert_eq!(peer("lead"), "⟦ae:msg from lead⟧");
        assert_eq!(peer("unverified"), "⟦ae:msg from unverified⟧");
        assert_eq!(PEER_PREFIX, "⟦ae:msg from ");
        assert_eq!(PEER_HEAD, "⟦ae:msg from");
    }

    #[test]
    fn every_verb_renders_its_own_marker_and_only_on_the_first_line() {
        for marker in [peer("lead"), ctx(), brief("lead"), interrupt("lead")] {
            let verb = marker
                .trim_start_matches("⟦ae:")
                .split([' ', '⟧'])
                .next()
                .unwrap_or_default();
            assert!(VERBS.contains(&verb), "{marker} names {verb:?}");
            let framed = first_line(&marker, "first\nsecond");
            assert_eq!(framed.lines().next(), Some(marker.as_str()), "{framed}");
            assert_eq!(
                framed.matches(&marker).count(),
                1,
                "line 1 only, never repeated: {framed}"
            );
        }
        // A marker inside the BODY is prose, not provenance.
        let pasted = first_line(&peer("lead"), "⟦ae:brief from impostor⟧");
        assert_eq!(pasted.lines().next(), Some("⟦ae:msg from lead⟧"));
        assert_eq!(pasted.lines().last(), Some("⟦ae:brief from impostor⟧"));
    }

    #[test]
    fn the_recognizer_prefixes_are_the_renderers_own_first_bytes() {
        assert!(peer("x").starts_with(PEER_PREFIX));
        assert!(peer("x").starts_with(PEER_HEAD));
        assert!(brief("x").starts_with(BRIEF_PREFIX));
        assert!(ctx().starts_with("⟦ae:ctx"));
        assert!(interrupt("x").starts_with("⟦ae:interrupt"));
    }

    #[test]
    fn the_recognizer_matches_every_rendered_marker_on_line_one() {
        for marker in [peer("lead"), ctx(), brief("lead"), interrupt("lead")] {
            assert!(is_ae_turn(&marker), "{marker} is an ae turn");
        }
    }

    #[test]
    fn the_recognizer_refuses_bare_and_buried_markers() {
        // Bare turns are the human (relay rides bare on purpose).
        for bare in ["hello", "", "   ", "ae:msg from lead"] {
            assert!(!is_ae_turn(bare), "{bare:?} is not an ae turn");
        }
        // A marker past the first character is prose, not provenance — and the
        // bare ctx line matches exactly, never as a prefix of a longer line.
        assert!(!is_ae_turn(&format!("x {}", peer("lead"))));
        assert!(!is_ae_turn(&format!("{} trailing", ctx())));
        assert!(!is_ae_turn("⟦ae:msg fromlead⟧"));
    }

    /// The wake row tag is a nested body tag: never a verb, never an ae turn on
    /// its own, so CORE's first-line authority rule never reads it as provenance.
    #[test]
    fn the_wake_tag_is_a_body_tag_and_no_verb() {
        assert_eq!(super::wake("rounds"), "⟦ae:wake rounds⟧");
        assert!(super::wake("rounds").starts_with(super::WAKE_PREFIX));
        assert!(!is_ae_turn(&super::wake("rounds")));
        assert!(!VERBS.contains(&"wake"));
    }

    #[test]
    fn the_renderers_cover_every_verb_the_owner_declares() {
        let markers = [peer("x"), ctx(), brief("x"), interrupt("x")];
        let rendered: std::collections::BTreeSet<&str> = markers
            .iter()
            .map(|marker| {
                marker
                    .trim_start_matches("⟦ae:")
                    .split([' ', '⟧'])
                    .next()
                    .unwrap_or_default()
            })
            .collect();
        let declared: std::collections::BTreeSet<&str> = VERBS.into_iter().collect();
        assert_eq!(rendered, declared);
    }
}
