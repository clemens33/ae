//! STUB for receipt (a): `scan` returns an empty outcome. The real scanner replaces it.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Violation,
    Argv,
    NoCommand,
    Safe,
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Start {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) class: Class,
    pub(crate) verb: String,
    pub(crate) command: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) starts: Vec<Start>,
    pub(crate) violations: Vec<Start>,
    pub(crate) stale: Vec<(String, String, String)>,
}

pub(crate) const EXEC_EXEMPT: &[(&str, &str, &str)] = &[
    (
        "src/l2_model/session_tmux.rs",
        "/m/watchdog",
        "a product argv expectation in assert_eq!, not a pane start",
    ),
    (
        "src/l2_model/session_tmux.rs",
        "/m/events-tail",
        "a product argv expectation in assert_eq!, not a pane start",
    ),
];

pub(crate) fn scan(_files: &[(&str, &str)], _exempt: &[(&str, &str, &str)]) -> Outcome {
    Outcome {
        starts: Vec::new(),
        violations: Vec::new(),
        stale: Vec::new(),
    }
}
