//! A fake a fixture has just made is run once here, untimed, before the fixture
//! starts any deadline.
//!
//! macOS checks each NEW executable once, at its first exec, one at a time and
//! with an online lookup. When the lookups are slow the fakes of parallel tests
//! queue, and a probe that execs a fake written a moment ago spends its whole
//! deadline in that queue. A copy of a checked file is a new file and is checked
//! again.
//!
//! The warm-up call must leave no trace: it records, draws and waits for
//! nothing.

#![allow(
    clippy::disallowed_methods,
    reason = "the warm-up rewrites a fake the calling fixture owns, in its own scratch"
)]

use std::path::Path;

/// The one argument of the warm-up call of a script.
const ARGUMENT: &str = "--ae-first-exec";

/// The early exit a shell fake gets. `case` leaves status 0 when it does not
/// match, so a fake with no line of its own still succeeds.
const SHELL_EXIT: &str = "case \"${1-}\" in --ae-first-exec) exit 0 ;; esac\n";

/// The early exit a perl fake gets.
const PERL_EXIT: &str = "exit 0 if @ARGV && $ARGV[0] eq '--ae-first-exec';\n";

/// Warm the fake SCRIPT at `path`, shell or perl by its `#!` line (a perl copy
/// under a tool's name is perl). It gains an exit for the warm-up call as its
/// second line, unless a copy already carries it, and is then run with that call.
#[track_caller]
pub(crate) fn script(path: &Path) {
    let Ok(body) = std::fs::read_to_string(path) else {
        panic!("warm-up: no readable script at {}", path.display());
    };
    let Some((first, rest)) = body.split_once('\n') else {
        panic!("warm-up: {} is one line", path.display());
    };
    let Some(interpreter) = first.strip_prefix("#!") else {
        panic!("warm-up: {} has no #! line", path.display());
    };
    // The program is the first word that is not `env`.
    let program = interpreter
        .split_whitespace()
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .find(|word| *word != "env");
    let exit = if program.is_some_and(super::support::is_shell) {
        SHELL_EXIT
    } else {
        PERL_EXIT
    };
    if !rest.starts_with(exit) {
        let guarded = format!("{first}\n{exit}{rest}");
        assert!(
            std::fs::write(path, guarded).is_ok(),
            "warm-up: rewrite {}",
            path.display()
        );
    }
    run(path, &[ARGUMENT]);
}

/// Warm a fake that is a COPY of `perl` under a tool's name.
#[track_caller]
pub(crate) fn perl(path: &Path) {
    run(path, &["-e", "0"]);
}

#[track_caller]
fn run(path: &Path, args: &[&str]) {
    let done = super::cli::helper(path).args(args).output();
    assert!(
        matches!(&done, Ok(out) if out.status.success()),
        "warm-up of {}: {done:?}",
        path.display()
    );
}
