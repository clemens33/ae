//! Regression pins from the gate review of the local timings rows, beside the
//! frozen `timings_spec.rs`. A signal that ends a recipe outside every `nest`
//! step writes no green row. A lane whose own cleanup fails records the
//! cleanup's status. Two writers that both see the file over its cap keep the
//! whole archive. A file-size limit on the append never becomes the recipe's
//! outcome. Each test runs the real `TIMINGS` text or the real justfile.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::cli::OwnedScratch;
use crate::parity::Invocation;
use crate::parity::capture::{ExitOutcome, raw};

use super::{justfile_variable, lane_over, ledger_checkout, read, root};

/// The exact header line of the timings file.
const HEADER: &str = "# ae-timings/1\tschema\tutc\trecipe\tstep\tseconds\texit\tcommit\ttree\tos\tarch\thost_class\tcpu\tcores\tmem_gib\tjobs\ttarget\tkind\ttests";

/// The rotation cap of the helper, in bytes.
const CAP: usize = 4_194_304;

/// A fake `wc` for the rotation race. It reads its input at once. The callers
/// take their turn by an exclusive create, never a `mkdir`. The first caller then
/// waits until a second caller has read too. The second caller waits until the
/// first writer's row is in the fresh file before it answers with its stale
/// over-cap count, so the second writer always judges a file that is gone.
const WC_BARRIER: &str = "\
n=$(/usr/bin/wc -c)
if (set -C; : >\"$TICKETS/wc-1\") 2>/dev/null; then
    i=0
    while [ ! -e \"$TICKETS/wc-2\" ] && [ \"$i\" -lt 200 ]; do sleep 0.05; i=$((i + 1)); done
elif (set -C; : >\"$TICKETS/wc-2\") 2>/dev/null; then
    i=0
    while ! grep -q '^ae-timings/1' .local/timings.tsv 2>/dev/null && [ \"$i\" -lt 200 ]; do sleep 0.05; i=$((i + 1)); done
fi
echo \"$n\"
";

/// A fake `wc` that holds two writers together twice. Each caller takes the
/// next free ticket by an exclusive create. Callers 1 and 2 (the two size checks)
/// and callers 3 and 4 (two rechecks after the election) each wait for their
/// peer. A caller also stops waiting once a row is in the active file, which is
/// how the winner learns that the loser appended without a recheck.
const WC_TOGETHER: &str = "\
n=$(/usr/bin/wc -c)
k=1
while ! (set -C; : >\"$TICKETS/wc-$k\") 2>/dev/null; do k=$((k + 1)); done
case $k in 1) peer=2 ;; 2) peer=1 ;; 3) peer=4 ;; *) peer=3 ;; esac
i=0
while [ ! -e \"$TICKETS/wc-$peer\" ] && ! grep -q '^ae-timings/1' .local/timings.tsv 2>/dev/null && [ \"$i\" -lt 200 ]; do sleep 0.05; i=$((i + 1)); done
echo \"$n\"
";

/// A fake `mkdir` that always reports success, as uutils `mkdir` 0.10.0 on
/// Ubuntu 26.04 was seen to do for two racing callers. The rotation election
/// must hold without a `mkdir` that reports one winner.
const MKDIR_NOT_ATOMIC: &str = "\
for last; do :; done
/bin/mkdir -p \"$last\" 2>/dev/null
exit 0
";

fn put(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap_or_else(|why| panic!("{}: {why}", parent.display()));
    }
    std::fs::write(path, text).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

/// A fake tool. A fake may replace a link to a real tool, so the link is
/// removed first: a write through it would change the real binary.
fn tool(path: &Path, body: &str) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
        Err(why) => panic!("{}: {why}", path.display()),
    }
    assert!(
        std::fs::symlink_metadata(path).is_err(),
        "{} is gone before the fake is written",
        path.display()
    );
    put(path, &format!("#!/bin/sh\n{body}"));
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn git(repo: &Path, base: &Path, args: &[&str]) {
    let mut run = Invocation::new("git")
        .env_cleared()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", base);
    for arg in args {
        run = run.arg(arg);
    }
    let done = raw::run(&run, repo, &base.join("git.out"), &base.join("git.err"))
        .unwrap_or_else(|why| panic!("git runs: {why}"));
    assert!(
        matches!(done.outcome(), ExitOutcome::Code(0)),
        "git {args:?}: {}",
        read(&base.join("git.err"))
    );
}

/// A clean throwaway checkout with the real justfile and the lane fixture's
/// fake `PATH`: `cargo`, `taplo`, `jobs-budget` and `uptime` answer at once.
fn fixture(base: &Path) -> PathBuf {
    let _ = lane_over(base, Some("6"), "exit 0\n");
    tool(&base.join("bin/taplo"), "exit 0\n");
    let repo = ledger_checkout(base);
    for name in ["justfile", ".gitignore"] {
        put(&repo.join(name), &read(&root().join(name)));
    }
    git(&repo, base, &["add", "justfile", ".gitignore"]);
    git(
        &repo,
        base,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "fixture",
        ],
    );
    repo
}

/// One run of the real justfile in `cwd`, on the fixture `PATH`.
fn just_run(base: &Path, cwd: &Path, args: &[&str]) -> (ExitOutcome, String) {
    let mut run = Invocation::new("just")
        .env_cleared()
        .env(
            "PATH",
            format!(
                "{}:/usr/bin:/bin:/usr/sbin:/sbin",
                base.join("bin").display()
            ),
        )
        .env("HOME", base)
        .env("TMPDIR", base)
        .env("AE_TEST_TMPDIR", base)
        .arg("--justfile")
        .arg(root().join("justfile"))
        .arg("--working-directory")
        .arg(cwd);
    for arg in args {
        run = run.arg(arg);
    }
    let done = raw::run(&run, cwd, &base.join("out"), &base.join("err"))
        .unwrap_or_else(|why| panic!("just {args:?}: {why}"));
    (done.outcome(), read(&base.join("err")))
}

/// One bash run of the real `TIMINGS` text followed by `tail`, in `cwd`, with
/// `fakes` before the system tools on `PATH`.
fn helper_run(base: &Path, cwd: &Path, fakes: &Path, tail: &str) -> (ExitOutcome, String) {
    let body = justfile_variable(&read(&root().join("justfile")), "TIMINGS");
    assert!(!body.is_empty(), "the TIMINGS helper exists");
    let run = Invocation::new("bash")
        .env_cleared()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", fakes.display()),
        )
        .env("HOME", base)
        .env("TICKETS", base)
        .arg("-c")
        .arg(format!("{body}\n{tail}"));
    let done = raw::run(&run, cwd, &base.join("out"), &base.join("err"))
        .unwrap_or_else(|why| panic!("the helper runs: {why}"));
    (done.outcome(), read(&base.join("err")))
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn rows(repo: &Path) -> Vec<String> {
    text(&repo.join(".local/timings.tsv"))
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

fn field(line: &str, index: usize) -> String {
    line.split('\t')
        .nth(index)
        .unwrap_or_else(|| panic!("field {index} of: {line}"))
        .to_owned()
}

/// A TERM that reaches `rust-lint` while it sizes itself, outside every `nest`
/// step, still ends the recipe. Its EXIT trap sees the previous command's 0,
/// and that 0 is no green run: the recipe writes no row.
#[test]
fn a_term_during_sizing_writes_no_green_row() {
    let base = OwnedScratch::root("gate", "tmreg-term");
    let repo = fixture(&base);
    // The sizing reads the budget in a command substitution, so the fake's
    // grandparent is the recipe shell.
    tool(
        &base.join("bin/jobs-budget"),
        "kill -TERM \"$(ps -o ppid= -p \"$PPID\" | tr -d ' ')\"\nsleep 1\necho 4\n",
    );
    let (outcome, stderr) = just_run(&base, &repo, &["rust-lint"]);
    assert!(
        !matches!(outcome, ExitOutcome::Code(0)),
        "the TERM still ends the recipe: {stderr}"
    );
    assert_eq!(
        rows(&repo),
        Vec::<String>::new(),
        "a run that never completed writes no row: {stderr}"
    );
    assert!(!stderr.contains("note: timings"), "{stderr}");
}

/// The real helper under the recipes' own shell options. A TERM outside `nest`
/// still ends the shell by that signal and writes no row. A completed run
/// writes its 0. A failing run and an explicit exit keep their status and
/// write it.
#[test]
fn the_trap_keeps_the_signal_and_writes_only_completed_greens() {
    let base = OwnedScratch::root("gate", "tmreg-trap");
    let repo = ledger_checkout(&base);
    let fakes = base.join("fakes");
    std::fs::create_dir_all(&fakes).unwrap_or_else(|why| panic!("{why}"));
    let start = "set -euo pipefail\ntimings_begin probe\ntimings_trap\n";
    for (tail, want) in [
        ("kill -TERM $$\nsleep 5\ntimings_done\n", None),
        ("true\ntimings_done\n", Some(0)),
        ("false\ntimings_done\n", Some(1)),
        ("exit 3\n", Some(3)),
    ] {
        let _ = std::fs::remove_file(repo.join(".local/timings.tsv"));
        let (outcome, stderr) = helper_run(&base, &repo, &fakes, &format!("{start}{tail}"));
        let all = rows(&repo);
        if let Some(code) = want {
            assert!(
                matches!(outcome, ExitOutcome::Code(c) if c == code),
                "{tail:?} keeps its status {code}: {stderr}"
            );
            assert_eq!(all.len(), 1, "{tail:?} writes one row: {stderr}");
            assert_eq!(field(&all[0], 5), code.to_string(), "{tail:?}");
        } else {
            assert!(
                matches!(outcome, ExitOutcome::Signalled),
                "the shell still dies by the TERM: {stderr}"
            );
            assert!(all.is_empty(), "no row for the TERM: {all:?}");
        }
    }
}

/// A green lane whose own cleanup then fails exits 1, and its row says 1: the
/// row carries the lane's final status, cleanup included. The fake `tmux`
/// answers every `list-sessions`, so the lane's server seems to outlive it.
#[test]
fn a_green_lane_with_a_failing_cleanup_records_the_cleanup_status() {
    let base = OwnedScratch::root("gate", "tmreg-clean");
    let repo = fixture(&base);
    let link = base.join("bin/tmux");
    let real = std::fs::read_link(&link).unwrap_or_else(|why| panic!("the linked tmux: {why}"));
    tool(
        &link,
        &format!(
            "case \" $* \" in *\" list-sessions \"*) exit 0 ;; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    );
    let (outcome, stderr) = just_run(&base, &repo, &["_tmux-isolated", "test", "--test", "it"]);
    assert!(
        matches!(outcome, ExitOutcome::Code(1)),
        "the failing cleanup is the lane's status: {stderr}"
    );
    assert!(stderr.contains("outlived its cleanup"), "{stderr}");
    let all = rows(&repo);
    assert_eq!(all.len(), 1, "one row: {stderr}");
    assert_eq!(
        field(&all[0], 5),
        "1",
        "the row carries the cleanup's status"
    );
    assert_eq!(
        field(&all[0], 16),
        "filtered",
        "the kind of a filtered lane"
    );
    assert_eq!(field(&all[0], 17), "-", "a filtered lane counts no tests");
}

/// Two writers both read the file over its cap, under a `mkdir` that always
/// reports success. Exactly one rotates; the other rechecks after the election and only
/// appends. The archive keeps the whole old file, and the fresh file holds the
/// header and both rows.
#[test]
fn two_writers_over_the_cap_keep_the_whole_archive() {
    let base = OwnedScratch::root("gate", "tmreg-rot");
    let repo = ledger_checkout(&base);
    let old = format!("{HEADER}\n{}\n", "x".repeat(CAP));
    put(&repo.join(".local/timings.tsv"), &old);
    let fakes = base.join("fakes");
    tool(&fakes.join("wc"), WC_BARRIER);
    tool(&fakes.join("mkdir"), MKDIR_NOT_ATOMIC);
    let (outcome, stderr) = helper_run(
        &base,
        &repo,
        &fakes,
        "w() { timings_begin probe; timings_write 0; }\nw & w & wait\n",
    );
    assert!(matches!(outcome, ExitOutcome::Code(0)), "{stderr}");
    assert!(
        text(&repo.join(".local/timings.old.tsv")) == old,
        "the archive is the whole old file: {stderr}"
    );
    let fresh = text(&repo.join(".local/timings.tsv"));
    assert_eq!(fresh.lines().next(), Some(HEADER), "{stderr}");
    assert_eq!(rows(&repo).len(), 2, "both rows: {fresh}");
}

/// Two writers judge the file over its cap at the same moment and enter the
/// election together, under a `mkdir` that always reports success. Exactly one wins and
/// rotates; the loser appends at once, so its row may land in the archive. The
/// archive starts with the whole old file, both rows survive, and no note and
/// no election file remain.
#[test]
fn two_writers_entering_the_election_together_rotate_once() {
    let base = OwnedScratch::root("gate", "tmreg-elect");
    let repo = ledger_checkout(&base);
    let old = format!("{HEADER}\n{}\n", "x".repeat(CAP));
    put(&repo.join(".local/timings.tsv"), &old);
    let fakes = base.join("fakes");
    tool(&fakes.join("wc"), WC_TOGETHER);
    tool(&fakes.join("mkdir"), MKDIR_NOT_ATOMIC);
    let (outcome, stderr) = helper_run(
        &base,
        &repo,
        &fakes,
        "w() { timings_begin probe; timings_write 0; }\nw & w & wait\n",
    );
    assert!(matches!(outcome, ExitOutcome::Code(0)), "{stderr}");
    assert!(!stderr.contains("note:"), "no writer gave up: {stderr}");
    let archive = text(&repo.join(".local/timings.old.tsv"));
    assert!(
        archive.starts_with(&old),
        "the archive starts with the whole old file: {stderr}"
    );
    let fresh = text(&repo.join(".local/timings.tsv"));
    assert_eq!(fresh.lines().next(), Some(HEADER), "{stderr}");
    let landed = archive
        .lines()
        .chain(fresh.lines())
        .filter(|line| line.starts_with("ae-timings/1\t"))
        .count();
    assert_eq!(landed, 2, "both rows survive: {fresh}");
    assert!(
        std::fs::symlink_metadata(repo.join(".local/timings.rotate")).is_err(),
        "the winner removed its election file"
    );
}

/// A FIFO already stands at the election path. A noclobber create would open it
/// and block until a reader comes, so the writer must lose the election and
/// append instead. The tail waits at most 5 s for the writer. A writer still
/// running then is named, and the tail opens the FIFO read-write: that open never
/// waits for a peer on Linux or macOS, and it releases a writer blocked on the
/// FIFO. The tail holds it for at most 5 s more, so the test cannot hang on it.
#[test]
fn a_fifo_at_the_election_path_never_blocks_the_writer() {
    let base = OwnedScratch::root("gate", "tmreg-fifo");
    let repo = ledger_checkout(&base);
    let old = format!("{HEADER}\n{}\n", "x".repeat(CAP));
    put(&repo.join(".local/timings.tsv"), &old);
    let fakes = base.join("fakes");
    let (outcome, stderr) = helper_run(
        &base,
        &repo,
        &fakes,
        "mkfifo .local/timings.rotate || exit 9\n\
         w() { timings_begin probe; timings_write 0; }\n\
         w & p=$!\n\
         i=0\n\
         while kill -0 \"$p\" 2>/dev/null && [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done\n\
         if kill -0 \"$p\" 2>/dev/null; then\n\
         echo 'the writer still ran after 5 s' >&2\n\
         exec 3<>.local/timings.rotate\n\
         i=0\n\
         while kill -0 \"$p\" 2>/dev/null && [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done\n\
         exec 3<&-\n\
         fi\n\
         wait \"$p\"\n",
    );
    assert!(matches!(outcome, ExitOutcome::Code(0)), "{stderr}");
    assert!(!stderr.contains("still ran"), "{stderr}");
    assert!(!stderr.contains("note:"), "{stderr}");
    let active = text(&repo.join(".local/timings.tsv"));
    assert!(active.starts_with(&old), "no rotation: {stderr}");
    assert_eq!(
        active
            .lines()
            .filter(|line| line.starts_with("ae-timings/1\t"))
            .count(),
        1,
        "the row is appended: {stderr}"
    );
    assert!(
        std::fs::symlink_metadata(repo.join(".local/timings.old.tsv")).is_err(),
        "no archive: {stderr}"
    );
}

/// The append would cross an inherited file-size limit. The writing subshell
/// ignores SIGXFSZ, so the write fails, the row is not written and one note says
/// so. The recipe shell keeps its status and prints no job report. Linux only:
/// macOS did not enforce the limit on these appends (measured on Darwin 27 with
/// bash 3.2 and 5.3), so the case proves nothing there.
#[cfg(target_os = "linux")]
#[test]
fn a_file_size_limit_on_the_append_never_becomes_the_recipe_status() {
    let base = OwnedScratch::root("gate", "tmreg-fsize");
    let repo = ledger_checkout(&base);
    let full = format!("{HEADER}\n# {}\n", "x".repeat(4096));
    put(&repo.join(".local/timings.tsv"), &full);
    let fakes = base.join("fakes");
    std::fs::create_dir_all(&fakes).unwrap_or_else(|why| panic!("{why}"));
    let (outcome, stderr) = helper_run(
        &base,
        &repo,
        &fakes,
        "set -euo pipefail\ntimings_begin probe\ntimings_trap\nulimit -f 1\nexit 3\n",
    );
    assert!(
        matches!(outcome, ExitOutcome::Code(3)),
        "the recipe keeps its status 3: {stderr}"
    );
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "one note and no job report: {stderr}");
    assert!(
        lines[0].starts_with("note: timings row not written: ")
            && lines[0].ends_with(" is not writable"),
        "{stderr}"
    );
    assert!(
        text(&repo.join(".local/timings.tsv")) == full,
        "the limited append changed nothing"
    );
}
