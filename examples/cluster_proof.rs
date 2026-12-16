//! The cluster proof verifier `just release-proof cluster=` and `cluster-check=` run:
//! `cluster_proof verify head=… tree=… job=… uid=… ns=… placement=… now=… job1=<path>
//! pods=<path> log=<path> pod2=<path> job2=<path> receipt=<path>`.
//!
//! The verifier and the command live in `ae::cluster_proof`; this example owns only the
//! process edges. Exit 0 prints the facts and has published the receipt, exit 1 prints one
//! `cluster-proof: refused: <token>: <text>` line, exit 2 is a usage error.

use std::io::Write as _;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let Ok(text) = arg.into_string() else {
            let _ = writeln!(std::io::stderr(), "cluster_proof: an argument is not UTF-8");
            return ExitCode::from(2);
        };
        args.push(text);
    }
    let outcome = ae::cluster_proof::command(&args);
    let mut stdout = std::io::stdout().lock();
    let written = stdout
        .write_all(outcome.stdout.as_bytes())
        .and_then(|()| stdout.flush());
    let _ = std::io::stderr().write_all(outcome.stderr.as_bytes());
    match written {
        Ok(()) => ExitCode::from(outcome.code),
        Err(_) => ExitCode::FAILURE,
    }
}
