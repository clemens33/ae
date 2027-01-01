//! SEED of the instance cards: the agreed signatures with inert bodies, compiled for tests only.
//!
//! It lets the acceptance tests compile and fail at run time. The product replaces this text and
//! registers the module for every build; only the two module lines below stay as they are.

use std::path::PathBuf;

use crate::telegram::bridge::Paths;

#[cfg(test)]
mod cards_spec;
#[cfg(test)]
pub(crate) mod fake_gh;

/// One card, as its text says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub rev: u64,
    pub at: i64,
    pub version: String,
    pub awake: String,
    pub decisions: u32,
    pub needs: u32,
    pub text: Vec<(String, String)>,
}

impl Card {
    /// The text of the card.
    #[must_use]
    pub fn render(&self) -> String {
        let _ = self;
        String::new()
    }
}

/// One start of the program. `body` is what the input file of a write holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub body: Vec<u8>,
}

/// What the program left: no code when it did not start or did not end in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub code: Option<i32>,
    pub out: Vec<u8>,
}

/// The one border to the outside.
#[must_use]
pub fn gh(call: &Call) -> Answer {
    #[cfg(test)]
    if let Some(answer) = fake_gh::answer(call) {
        return answer;
    }
    let _ = call;
    Answer {
        code: None,
        out: Vec::new(),
    }
}

/// Read one card.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Card> {
    let _ = bytes;
    None
}

/// One pass of the elected writer.
pub fn pass(paths: &Paths, now: i64) {
    let _ = (paths, now);
}

/// The lines of the board, from the saved state only.
#[must_use]
pub fn board_lines(paths: &Paths, now: i64) -> Vec<String> {
    let _ = (paths, now);
    Vec::new()
}

/// The one line of the doctor, from the saved state only.
#[must_use]
pub fn doctor_line(paths: &Paths, now: i64) -> Option<String> {
    let _ = (paths, now);
    None
}
