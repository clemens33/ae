//! The `desk` session helper: show the orchestrator's board, or let the
//! orchestrator seat replace it.
//!
//! `desk` and `desk show` print the board in the input spelling and need no
//! proof: they read this session's own record. `desk check [--all]` compares
//! it with what ae owes the owner, read-only and also without proof
//! ([`crate::deskcheck`]). `desk set [--dry-run] [<file>|-]` replaces
//! the whole board. The caller is proved to be this session's orchestrator
//! seat BEFORE any input is read, so an ordinary caller never has a file or
//! its standard input touched, and again under the writer lock by
//! [`deskstore::publish_admitted`], which carries that first proof and refuses
//! unless the second is the same seat. Every refusal says `desk set REFUSED`, changes
//! nothing and prints nothing on stdout. A dry run performs the input and
//! caller checks without taking the writer lock or publishing.

use std::io::{self, Read, Write};
use std::path::Path;

use crate::desk::{self as record, INPUT_CAP, backlog};
use crate::deskcheck;
use crate::deskstore::{self, ReadError, Rendered, render_backlog, render_set};
use crate::relay::Observed;
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::store::{self, SourceRead};
use crate::time::Timestamp;

#[cfg(test)]
#[path = "desk/backlog_cmd_tests.rs"]
mod backlog_cmd_tests;
#[cfg(test)]
#[path = "desk/cmd_tests.rs"]
mod cmd_tests;

/// What `desk` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Command<'a> {
    /// Print the board.
    Show,
    /// Replace it from this file, or from standard input.
    Set(Option<&'a str>),
    /// Validate the replacement without writing it.
    DryRun(Option<&'a str>),
    /// Compare the board with the obligations of the fleet; `all` lifts the cut
    /// of the known-closed list.
    Check { all: bool },
    /// Print the backlog.
    BacklogShow,
    /// Replace the backlog from this file, or from standard input.
    BacklogSet(Option<&'a str>),
}

/// Why an argv is no command: a bare `-` is standard input, every other word
/// after `set` is a file, except the leading `--dry-run` flag.
fn parse(tail: &[String]) -> Option<Command<'_>> {
    let words: Vec<&str> = tail.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["show"] => Some(Command::Show),
        ["set"] | ["set", "-"] => Some(Command::Set(None)),
        ["set", "--dry-run"] | ["set", "--dry-run", "-"] => Some(Command::DryRun(None)),
        ["set", "--dry-run", path] => Some(Command::DryRun(Some(path))),
        ["set", path] => Some(Command::Set(Some(path))),
        ["backlog"] | ["backlog", "show"] => Some(Command::BacklogShow),
        ["backlog", "set"] | ["backlog", "set", "-"] => Some(Command::BacklogSet(None)),
        ["backlog", "set", path] => Some(Command::BacklogSet(Some(path))),
        ["check"] => Some(Command::Check { all: false }),
        ["check", "--all"] => Some(Command::Check { all: true }),
        _ => None,
    }
}

/// The board as `desk show` prints it, or the reason it cannot.
fn show(dir: &Path, out: &mut impl Write, err: &mut impl Write) -> io::Result<u8> {
    match deskstore::read(dir) {
        Ok(None) => {
            writeln!(out, "no board set")?;
            Ok(0)
        }
        Ok(Some(desk)) => {
            out.write_all(record::render_input(&desk.items).as_bytes())?;
            Ok(0)
        }
        Err(why @ (ReadError::NotRegular | ReadError::TooLarge | ReadError::Io(_))) => {
            writeln!(err, "desk show: the board record cannot be read: {why}")?;
            Ok(EXIT_FAILED)
        }
        Err(ReadError::Parse(why)) => {
            writeln!(
                err,
                "desk show: the board record is damaged ({why}); set the board again to repair it"
            )?;
            Ok(EXIT_FAILED)
        }
    }
}

/// The backlog as `desk backlog show` prints it, without the parked dates, or
/// the reason it cannot.
fn show_backlog(dir: &Path, out: &mut impl Write, err: &mut impl Write) -> io::Result<u8> {
    match deskstore::read_backlog(dir) {
        Ok(None) => {
            writeln!(out, "no backlog set")?;
            Ok(0)
        }
        Ok(Some(kept)) => {
            out.write_all(backlog::render_input(&backlog::drafts(&kept.items)).as_bytes())?;
            Ok(0)
        }
        Err(why @ (ReadError::NotRegular | ReadError::TooLarge | ReadError::Io(_))) => {
            writeln!(
                err,
                "desk backlog show: the backlog record cannot be read: {why}"
            )?;
            Ok(EXIT_FAILED)
        }
        Err(ReadError::Parse(why)) => {
            writeln!(
                err,
                "desk backlog show: the backlog record is damaged ({why}); set the backlog again to repair it"
            )?;
            Ok(EXIT_FAILED)
        }
    }
}

/// The input of a board set: [`input_up_to`] the board's cap.
fn input(source: Option<&str>, stdin: &mut impl Read) -> Result<Vec<u8>, String> {
    input_up_to(source, stdin, INPUT_CAP)
}

/// The input of a set whose grammar allows `limit` bytes, at most one byte
/// over it so the grammar can refuse an oversize text by name: a file is read
/// without opening a node that is not a regular file, standard input is read
/// as far as the cap.
fn input_up_to(
    source: Option<&str>,
    stdin: &mut impl Read,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let cap = limit as u64 + 1;
    let Some(path) = source else {
        let mut bytes = Vec::new();
        stdin
            .take(cap)
            .read_to_end(&mut bytes)
            .map_err(|why| format!("cannot read standard input: {why}"))?;
        return Ok(bytes);
    };
    match store::read_capped(Path::new(path), cap) {
        Ok(SourceRead::Ready(bytes)) => Ok(bytes),
        Ok(SourceRead::Absent) => Err(format!("cannot read {path}: no such file")),
        Ok(SourceRead::Invalid(why)) => Err(format!("{path} is not a regular file: {why}")),
        Ok(SourceRead::Unreadable(why)) => Err(format!("cannot read {path}: {why}")),
        Err(store::Oversized) => Err(format!("{path} is longer than {limit} bytes")),
    }
}

fn refuse(why: &str) -> Rendered {
    render_set(&Err(deskstore::SetError::Admission(why.to_owned())), 0)
}

fn refuse_backlog(why: &str) -> Rendered {
    render_backlog(&Err(deskstore::SetError::Admission(why.to_owned())), 0)
}

/// The refusal of an input the grammar rejects: `input line <n>: <reason>`, or
/// `input: <reason>` when the whole text is at fault.
fn grammar_refusal(why: &record::ParseError) -> String {
    if why.line == 0 {
        format!("input: {why}")
    } else {
        format!("input {why}")
    }
}

/// The helper body: `tail` is everything after the helper's name, `observe`
/// reads the calling pane afresh on every call, and `stdin` is the process's
/// own standard input.
///
/// # Errors
///
/// A failed write to `out` or `err`.
pub(crate) fn run(
    dir: &Path,
    tail: &[String],
    observe: &mut impl FnMut() -> Option<Observed>,
    now: Timestamp,
    stdin: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let rendered = match parse(tail) {
        None => {
            writeln!(err, "{USAGE}")?;
            return Ok(EXIT_USAGE);
        }
        Some(Command::Show) => return show(dir, out, err),
        Some(Command::BacklogShow) => return show_backlog(dir, out, err),
        Some(Command::Check { all }) => return deskcheck::run(dir, all, out, err),
        Some(Command::Set(source)) => set(dir, source, observe, now, stdin, false),
        Some(Command::DryRun(source)) => set(dir, source, observe, now, stdin, true),
        Some(Command::BacklogSet(source)) => set_backlog(dir, source, observe, now, stdin),
    };
    out.write_all(rendered.stdout.as_bytes())?;
    err.write_all(rendered.stderr.as_bytes())?;
    Ok(rendered.code)
}

fn set(
    dir: &Path,
    source: Option<&str>,
    observe: &mut impl FnMut() -> Option<Observed>,
    now: Timestamp,
    stdin: &mut impl Read,
    dry_run: bool,
) -> Rendered {
    let admitted = match deskstore::admit_caller(dir, observe) {
        Ok(admitted) => admitted,
        Err(denied) => return render_set(&Err(denied), 0),
    };
    let bytes = match input(source, stdin) {
        Ok(bytes) => bytes,
        Err(why) => return refuse(&why),
    };
    let items = match record::parse_input_all(&bytes) {
        Ok(items) => items,
        Err(errors) => {
            let reasons = errors.iter().map(grammar_refusal).collect::<Vec<_>>();
            return refuse(&reasons.join("\n"));
        }
    };
    let total = items.len();
    if dry_run {
        return match deskstore::validate_admitted(dir, &admitted, observe) {
            Ok(()) => Rendered {
                code: 0,
                stdout: format!("desk set --dry-run: valid ({total} items)\n"),
                stderr: String::new(),
            },
            Err(denied) => render_set(&Err(denied), 0),
        };
    }
    render_set(
        &deskstore::publish_admitted(dir, &admitted, observe, items, now),
        total,
    )
}

/// `desk backlog set`: the same proof before any input is read and again under
/// the writer lock as [`set`], then the backlog's own grammar and record. It
/// never reads or writes the board.
fn set_backlog(
    dir: &Path,
    source: Option<&str>,
    observe: &mut impl FnMut() -> Option<Observed>,
    now: Timestamp,
    stdin: &mut impl Read,
) -> Rendered {
    let admitted = match deskstore::admit_caller(dir, observe) {
        Ok(admitted) => admitted,
        Err(denied) => return render_backlog(&Err(denied), 0),
    };
    let bytes = match input_up_to(source, stdin, backlog::INPUT_CAP) {
        Ok(bytes) => bytes,
        Err(why) => return refuse_backlog(&why),
    };
    let drafts = match backlog::parse_input(&bytes) {
        Ok(drafts) => drafts,
        Err(why) => return refuse_backlog(&grammar_refusal(&why)),
    };
    let total = drafts.len();
    render_backlog(
        &deskstore::publish_backlog_admitted(dir, &admitted, observe, drafts, now),
        total,
    )
}

/// What `desk` prints for an argv it does not know. The static `--help` of the
/// helper link (`l6_shell/shim.rs`) says the same in fewer words.
const USAGE: &str = "Usage: desk show\n       desk set [--dry-run] [<file>|-]\n       desk check [--all]\n       desk backlog show\n       desk backlog set [<file>|-]\nThe board replaces whole: `desk set` reads the complete board from a file or standard input. Add --dry-run to validate without writing.\nThe backlog is a second list, also replaced whole by `desk backlog set`, that the board never shows. To move an item off the board, run `desk backlog set` with the item first, and run `desk set` without it only after that command exits 0.";
