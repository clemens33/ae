//! Scaffold for the frozen seat acceptance in `compose_spec.rs`, compiled for tests only.
//!
//! It carries the signatures of the seat interface and refuses every call. No request and no seat
//! can exist here, because each holds an uninhabited field. The product replaces this whole file.

use std::convert::Infallible;
use std::path::Path;

use crate::config::ResolvedCommand;
use crate::tool::ToolKind;

/// The one answer of this scaffold.
const ABSENT: &str = "the compose module is not built yet";

/// One word that names a seat, read by its syntax alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatRequest {
    never: Infallible,
}

impl SeatRequest {
    /// Read one word without any lookup.
    ///
    /// # Errors
    ///
    /// Always: there is no parser yet.
    pub fn parse(_word: &str) -> Result<Self, String> {
        Err(ABSENT.to_owned())
    }

    /// The word this request holds.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self.never {}
    }

    /// Whether the word composes a seat, rather than naming a profile.
    #[must_use]
    pub fn is_composed(&self) -> bool {
        match self.never {}
    }
}

/// One seat, resolved against the operator's global config.
pub struct Seat {
    never: Infallible,
}

impl Seat {
    /// The canonical word, safe to show.
    #[must_use]
    pub fn word(&self) -> &str {
        match self.never {}
    }

    /// The `[clients]` label.
    #[must_use]
    pub fn client(&self) -> Option<&str> {
        match self.never {}
    }

    /// The full model id.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        match self.never {}
    }

    /// The requested effort, `None` for the default of the client.
    #[must_use]
    pub fn effort(&self) -> Option<&str> {
        match self.never {}
    }

    /// The harness of the seat.
    #[must_use]
    pub fn tool(&self) -> ToolKind {
        match self.never {}
    }

    /// Whether the seat came from a composed word.
    #[must_use]
    pub fn is_composed(&self) -> bool {
        match self.never {}
    }

    /// The command of a pane.
    #[must_use]
    pub fn interactive(&self) -> &ResolvedCommand {
        match self.never {}
    }

    /// The plan of an unattended run.
    ///
    /// # Errors
    ///
    /// None yet: no seat exists.
    pub fn headless(&self) -> Result<HeadlessPlan, String> {
        match self.never {}
    }

    /// The inherited variables that would outrank the request.
    #[must_use]
    pub fn unset_env(&self) -> &'static [&'static str] {
        match self.never {}
    }

    /// The account variable to take from the child when it names a configured foreign account.
    #[must_use]
    pub fn inherited_account_to_clear(&self, _inherited: Option<&Path>) -> Option<&'static str> {
        match self.never {}
    }
}

/// What the standard output of an unattended run holds.
pub enum Output {
    /// One JSON result object of Claude.
    ClaudeJson,
    /// The final text of Codex.
    LastMessage,
}

/// One unattended run: the prompt arrives on standard input.
pub struct HeadlessPlan {
    /// The executable.
    pub program: String,
    /// The arguments, without the executable.
    pub args: Vec<String>,
    /// The variables to set.
    pub env: Vec<(String, String)>,
    /// The variables to remove before `env` is applied.
    pub unset_env: &'static [&'static str],
    /// How to read the answer.
    pub output: Output,
}

/// Resolve one word against the global config file and the home of the operator.
///
/// # Errors
///
/// Always: there is no resolver yet.
pub fn resolve(_word: &str, _global: &Path, _home: Option<&Path>) -> Result<Seat, String> {
    Err(ABSENT.to_owned())
}
