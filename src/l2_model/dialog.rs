//! A seat whose screen the watchdog cannot read: the dialog-stuck episode
//! decision, its frame hash and its notice receipts.
//!
//! RED stub: every function returns its neutral value; the behaviour lands
//! with the implementation.

use crate::events::{Event, SessionKey};

/// Why an episode opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// Three consecutive modelled unknown readings.
    Unknown3,
    /// A reseat refused because the frame reads unknown.
    ReseatRefused,
    /// Silent past the seat's declared bound at an unknown frame.
    PastBound,
}

/// One tool start: `<slot>:<launch_id>:<pid>` and the process start time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The start token.
    pub start: String,
    /// The process start time (`lstart`).
    pub start_at: String,
}

/// One cycle's checked reading of the seat's screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sample {
    /// No checked screen this cycle.
    Missing,
    /// A frame the model knows.
    Known(Start),
    /// A frame the model cannot read, with its hash.
    Unknown {
        /// The running start.
        start: Start,
        /// The frame hash.
        frame: String,
    },
}

/// The `profile=` value of an open row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    /// A valid profile key.
    Key(String),
    /// A valid key too long to show.
    Long,
    /// A value that is not a profile key.
    Unreadable,
    /// No profile.
    None,
}

/// One open episode, as its open row records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    /// The minted episode id.
    pub id: String,
    /// Why it opened.
    pub cause: Cause,
    /// The start it opened on.
    pub start: Start,
    /// The frame hash it opened on.
    pub frame: String,
    /// The index of its open row.
    pub at: usize,
    /// The target agent.
    pub agent: String,
    /// The target pane.
    pub pane: String,
    /// The target profile.
    pub profile: Profile,
}

/// The proof that the seat's own queued reseat is current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldProof {
    /// The launch id the request names.
    pub launch: String,
}

/// One cycle's decision for one seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing to write.
    Hold,
    /// Open an episode.
    Open(Cause),
    /// Close the open episode.
    Close {
        /// The episode id.
        id: String,
        /// Why it closed.
        why: &'static str,
    },
}

/// The hash of the visible rows. RED stub: empty.
#[must_use]
pub fn frame_hash(_screen: &str) -> String {
    String::new()
}

/// The seat's open episode. RED stub: none.
#[must_use]
pub fn open_episode(_events: &[Event], _session: SessionKey<'_>, _slot: &str) -> Option<Episode> {
    None
}

/// The decision for this cycle. RED stub: hold.
#[must_use]
pub fn step(
    _events: &[Event],
    _session: SessionKey<'_>,
    _slot: &str,
    _agent: &str,
    _sample: &Sample,
    _streak: u32,
    _modelled: bool,
) -> Step {
    Step::Hold
}

/// The early open of a held self-reseat. RED stub: none.
#[must_use]
pub fn held_open(
    _events: &[Event],
    _session: SessionKey<'_>,
    _slot: &str,
    _sample: &Sample,
    _proof: Option<&HeldProof>,
) -> Option<Cause> {
    None
}

/// The owner notice text. RED stub: empty.
#[must_use]
pub fn owner_text(_name: &str, _episode: &Episode) -> String {
    String::new()
}

/// Whether the owner notice of this episode was written. RED stub: false.
#[must_use]
pub fn owner_told(_events: &[Event], _episode: &str) -> bool {
    false
}

/// Whether the lead notice of this episode reached this slot. RED stub: false.
#[must_use]
pub fn lead_told(_events: &[Event], _episode: &str, _slot: &str) -> bool {
    false
}

#[cfg(test)]
#[path = "dialog_spec.rs"]
mod spec;
