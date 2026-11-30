//! Frozen acceptance for slice 1 of the local timings rows.
//!
//! Every instrumented recipe run appends exactly one tab-separated row to
//! `<main checkout>/.local/timings.tsv`, green or red, and never changes the
//! recipe's outcome. The file is not the gate ledger and not a receipt; those
//! keep their pinned shapes. `rust-fmt-check`, `lint` and `format-check` are
//! deliberately out of slice 1: their final `exec` hides the exit status from
//! an `EXIT` trap, and the #340 proof is not in this slice. The real `justfile`
//! runs in a throwaway git checkout with a fake `PATH`: `cargo`, `taplo` and the
//! lane's `jobs-budget`/`uptime` answer in constant time, so no nextest, no
//! clippy and none of the 13k tests run here.
//!
//! The producer installs this file byte-identically, adds `mod timings_spec;`
//! after `mod relpar_regress;` in `gate.rs`, and changes nothing else in it.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use crate::cli::OwnedScratch;
use crate::parity::Invocation;
use crate::parity::capture::ExitOutcome;
use crate::parity::capture::raw;

use super::{junit_report, justfile_variable, lane_over, ledger_checkout, read, recipe_text, root};

/// The exact header the helper writes once, before the first data row.
const HEADER: &str = "# ae-timings/1\tschema\tutc\trecipe\tstep\tseconds\texit\tcommit\ttree\tos\tarch\thost_class\tcpu\tcores\tmem_gib\tjobs\ttarget\tkind\ttests";

/// The first data field, repeated in every row.
const SCHEMA: &str = "ae-timings/1";

/// The pinned data-field count.
const FIELDS: usize = 18;

/// The fake `cargo` of the fixture: nextest copies a canned JUnit report, the
/// selector prints a canned answer, and each other leg can be made red by a
/// one-line exit file. Everything else exits 0.
const CARGO_FAKE: &str = "\
case \"$1\" in
  nextest)
    mkdir -p target/nextest/default
    rm -f target/nextest/default/junit.xml
    [ ! -f \"$AE_TEST_TMPDIR/report.xml\" ] || cp \"$AE_TEST_TMPDIR/report.xml\" target/nextest/default/junit.xml
    [ ! -f \"$AE_TEST_TMPDIR/nextest-exit\" ] || exit \"$(cat \"$AE_TEST_TMPDIR/nextest-exit\")\"
    ;;
  run) [ ! -f \"$AE_TEST_TMPDIR/selector-answer\" ] || cat \"$AE_TEST_TMPDIR/selector-answer\" ;;
  clippy) [ ! -f \"$AE_TEST_TMPDIR/clippy-exit\" ] || exit \"$(cat \"$AE_TEST_TMPDIR/clippy-exit\")\" ;;
  deny) [ ! -f \"$AE_TEST_TMPDIR/deny-exit\" ] || exit \"$(cat \"$AE_TEST_TMPDIR/deny-exit\")\" ;;
  check) [ ! -f \"$AE_TEST_TMPDIR/check-exit\" ] || exit \"$(cat \"$AE_TEST_TMPDIR/check-exit\")\" ;;
esac
";

fn put(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap_or_else(|why| panic!("{}: {why}", parent.display()));
    }
    std::fs::write(path, text).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn sh(path: &Path, body: &str) {
    put(path, &format!("#!/bin/sh\n{body}"));
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn mode(path: &Path, bits: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits))
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn git(repo: &Path, base: &Path, args: &[&str]) -> String {
    let mut run = Invocation::new("git")
        .env_cleared()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", base);
    for arg in args {
        run = run.arg(arg);
    }
    let done = raw::run(&run, repo, &base.join("git.out"), &base.join("git.err"))
        .unwrap_or_else(|why| panic!("git runs: {why}"));
    let stderr = read(&base.join("git.err"));
    assert!(
        matches!(done.outcome(), ExitOutcome::Code(0)),
        "git {args:?}: {stderr}"
    );
    read(&base.join("git.out"))
}

/// The smallest world a recipe needs: a clean throwaway git checkout with the
/// real justfile, `.gitignore` (so `.local` and `target` stay untracked) and
/// the Mac subset manifest, plus the fake `PATH` of the lane fixture. The fake
/// cargo answers nextest from a canned JUnit report and the selector from a
/// canned answer; every other fake tool exits 0.
fn fixture(base: &Path) -> PathBuf {
    let _ = lane_over(base, Some("6"), CARGO_FAKE);
    let bin = base.join("bin");
    sh(&bin.join("taplo"), "exit 0\n");
    let repo = ledger_checkout(base);
    let branch = git(&repo, base, &["rev-parse", "--abbrev-ref", "HEAD"]);
    if branch.trim() != "main" {
        git(&repo, base, &["branch", "-m", "main"]);
    }
    put(&repo.join("justfile"), &read(&root().join("justfile")));
    put(&repo.join(".gitignore"), &read(&root().join(".gitignore")));
    put(
        &repo.join(".config/macos-subset"),
        &read(&root().join(".config/macos-subset")),
    );
    git(
        &repo,
        base,
        &["add", "justfile", ".gitignore", ".config/macos-subset"],
    );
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

/// Link the first bash >= 4.4 on the test process PATH into the fixture bin:
/// `test-affected` refuses under macOS `/bin/bash` 3.2 (BASH_FLOOR), and the
/// recipe's `#!/usr/bin/env bash` must resolve a real 4.4 shell there.
fn link_bash(base: &Path) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("bash");
        if !candidate.is_file() {
            continue;
        }
        let out = base.join("bash.out");
        let err = base.join("bash.err");
        let run = Invocation::new(&candidate)
            .env_cleared()
            .arg("-c")
            .arg("printf '%s' \"${BASH_VERSION-}\"");
        if raw::run(&run, base, &out, &err).is_err() {
            continue;
        }
        let version = read(&out);
        let mut parts = version.split(['.', '(']);
        let major: u32 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let minor: u32 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        if (major, minor) >= (4, 4) {
            symlink(&candidate, base.join("bin/bash"))
                .unwrap_or_else(|why| panic!("the linked bash: {why}"));
            return;
        }
    }
    panic!("test-affected needs a bash >= 4.4 on PATH for the fixture");
}

/// One `just` recipe run of the real justfile, with `cwd` as the checkout it
/// runs in and the fixture `PATH` of [`fixture`].
fn just_run(
    base: &Path,
    cwd: &Path,
    recipe: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> (ExitOutcome, String) {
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
        .arg(cwd)
        .arg(recipe);
    for arg in args {
        run = run.arg(arg);
    }
    for &(key, value) in env {
        run = run.env(key, value);
    }
    let done = raw::run(&run, cwd, &base.join("out"), &base.join("err"))
        .unwrap_or_else(|why| panic!("just {recipe}: {why}"));
    (done.outcome(), read(&base.join("err")))
}

fn capture(base: &Path, program: &str, args: &[&str]) -> String {
    let mut run = Invocation::new(program)
        .env_cleared()
        .env("PATH", "/usr/bin:/bin");
    for arg in args {
        run = run.arg(arg);
    }
    let _ = raw::run(
        &run,
        base,
        &base.join("capture.out"),
        &base.join("capture.err"),
    );
    read(&base.join("capture.out")).trim().to_owned()
}

/// The class word the helper must derive when no override exists:
/// `<os>-<arch>-<cores>c`, with the same OS, arch and core readings.
fn derived_host_class(base: &Path) -> String {
    let os = match capture(base, "uname", &["-s"]).as_str() {
        "Darwin" => "macos",
        "Linux" => "linux",
        _ => return "unknown".to_owned(),
    };
    let arch = match capture(base, "uname", &["-m"]).as_str() {
        "x86_64" | "amd64" => "x64",
        "arm64" | "aarch64" => "arm64",
        _ => return "unknown".to_owned(),
    };
    let cores = capture(base, "getconf", &["_NPROCESSORS_ONLN"]);
    if cores.is_empty() || cores == "0" || !cores.chars().all(|c| c.is_ascii_digit()) {
        return "unknown".to_owned();
    }
    format!("{os}-{arch}-{cores}c")
}

fn text(repo: &Path) -> String {
    std::fs::read_to_string(repo.join(".local/timings.tsv")).unwrap_or_default()
}

fn header(repo: &Path) -> String {
    text(repo).lines().next().unwrap_or_default().to_owned()
}

fn rows(repo: &Path) -> Vec<String> {
    text(repo)
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

fn field<'a>(line: &'a str, index: usize) -> &'a str {
    line.split('\t')
        .nth(index)
        .unwrap_or_else(|| panic!("field {index} of: {line}"))
}

fn green(outcome: &ExitOutcome) -> bool {
    matches!(outcome, ExitOutcome::Code(0))
}

/// The frozen grammar of one data row: 18 fields, the pinned header schema,
/// printable ASCII without a tab, at most 512 bytes, and every field's shape.
fn check_row(line: &str) {
    assert!(line.len() <= 512, "a row stays under 512 bytes: {line:?}");
    assert!(
        !line.contains('\r') && !line.contains('\n'),
        "no CR or LF in a row: {line:?}"
    );
    let fields: Vec<&str> = line.split('\t').collect();
    assert_eq!(fields.len(), FIELDS, "field count of: {line:?}");
    assert_eq!(fields[0], SCHEMA, "schema of: {line:?}");
    assert!(
        fields[1].len() == 20
            && fields[1].ends_with('Z')
            && fields[1].as_bytes()[4] == b'-'
            && fields[1].as_bytes()[7] == b'-'
            && fields[1].as_bytes()[10] == b'T'
            && fields[1].as_bytes()[13] == b':',
        "utc start of: {line:?}"
    );
    assert!(
        fields[2]
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && fields[2]
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && fields[2].len() <= 32,
        "recipe of: {line:?}"
    );
    assert_eq!(fields[3], "-", "step is reserved in slice 1: {line:?}");
    assert!(
        fields[4].parse::<u32>().is_ok(),
        "whole seconds of: {line:?}"
    );
    assert!(
        fields[5].parse::<u16>().is_ok_and(|code| code <= 255),
        "exit status of: {line:?}"
    );
    assert!(
        fields[6] == "-"
            || (fields[6].len() >= 7
                && fields[6].len() <= 40
                && fields[6].chars().all(|c| c.is_ascii_hexdigit())),
        "commit of: {line:?}"
    );
    assert!(
        matches!(fields[7], "clean" | "dirty" | "-"),
        "tree of: {line:?}"
    );
    assert!(
        matches!(fields[8], "linux" | "macos" | "unknown"),
        "os of: {line:?}"
    );
    assert!(
        fields[9] == "unknown"
            || (fields[9].len() <= 16
                && fields[9]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')),
        "arch of: {line:?}"
    );
    assert!(
        fields[10] == "unknown"
            || (fields[10]
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_lowercase())
                && fields[10].len() <= 24
                && fields[10]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')),
        "host class of: {line:?}"
    );
    assert!(
        fields[11] == "unknown"
            || (!fields[11].is_empty()
                && fields[11].len() <= 64
                && fields[11].chars().all(|c| c.is_ascii_graphic() || c == ' ')),
        "cpu of: {line:?}"
    );
    assert!(
        fields[12] == "-" || fields[12].parse::<u16>().is_ok_and(|cores| cores > 0),
        "cores of: {line:?}"
    );
    assert!(
        fields[13] == "-" || fields[13].parse::<u16>().is_ok(),
        "mem_gib of: {line:?}"
    );
    assert!(
        fields[14] == "-" || fields[14].parse::<u16>().is_ok_and(|jobs| jobs > 0),
        "jobs of: {line:?}"
    );
    assert_eq!(fields[15], "unknown", "target is unknown in slice 1");
    assert!(
        matches!(fields[16], "whole" | "subset" | "filtered" | "-"),
        "kind of: {line:?}"
    );
    assert!(
        fields[17] == "-" || fields[17].parse::<u32>().is_ok(),
        "tests of: {line:?}"
    );
}

/// Three leaf recipes, one row each, from the same checkout and from a linked
/// worktree: the main checkout's one file, never the worktree's own.
#[test]
fn each_instrumented_leaf_writes_one_row_of_the_pinned_shape() {
    let base = OwnedScratch::root("gate", "timings-leaf");
    let repo = fixture(&base);
    let cases = [
        ("rust-lint", "6"),
        ("rust-fuzz-check", "4"),
        ("rust-deny", "-"),
    ];
    for (recipe, jobs) in cases {
        let before = rows(&repo).len();
        let (outcome, stderr) = just_run(&base, &repo, recipe, &[], &[]);
        assert!(green(&outcome), "{recipe}: {stderr}");
        let all = rows(&repo);
        assert_eq!(
            all.len(),
            before + 1,
            "{recipe} must append exactly one row: {all:?}"
        );
        let row = &all[before];
        check_row(row);
        assert_eq!(field(row, 2), recipe, "{recipe}: {row}");
        assert_eq!(field(row, 7), "clean", "{recipe}: {row}");
        assert_eq!(field(row, 14), jobs, "{recipe}: {row}");
        assert_eq!(field(row, 16), "-", "{recipe}: {row}");
        assert_eq!(field(row, 17), "-", "{recipe}: {row}");
        assert!(
            !stderr.contains("note: timings"),
            "{recipe} is quiet: {stderr}"
        );
    }
    assert_eq!(header(&repo), HEADER, "the header is pinned");

    let linked = base.join("linked");
    let linked_arg = linked.to_str().unwrap_or_default();
    git(
        &repo,
        &base,
        &["worktree", "add", "-q", linked_arg, "-b", "wt"],
    );
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &linked, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    assert_eq!(rows(&repo).len(), before + 1, "the main checkout's file");
    assert!(
        !linked.join(".local/timings.tsv").exists(),
        "never the linked worktree's own"
    );
}

/// The lane callers: whole with a JUnit count, filtered, subset, and
/// `test-affected` with its nested leaf rows.
#[test]
fn each_lane_caller_writes_one_labelled_row() {
    let base = OwnedScratch::root("gate", "timings-lane");
    let repo = fixture(&base);
    link_bash(&base);
    put(&base.join("report.xml"), &junit_report(40, 0.5, 120.0));

    // `rust-test` -> one lane row named `test`, whole, 40 tests, 6 jobs.
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "rust-test", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(all.len(), before + 1, "{all:?}");
    let row = &all[before];
    check_row(row);
    assert_eq!(field(row, 2), "test", "the lane's own name");
    assert_eq!(field(row, 14), "6");
    assert_eq!(field(row, 16), "whole");
    assert_eq!(field(row, 17), "40");
    assert!(
        stderr.contains("gate ledger: 40 tests, wall 120.0 s on 6 threads"),
        "{stderr}"
    );

    // `guards` -> only its filtered lane row, also named `test`; the pinned
    // body carries no label and the `rust-fmt-check` dependency writes no row.
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "guards", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(all.len(), before + 1, "{all:?}");
    let guard = &all[before];
    check_row(guard);
    assert_eq!(field(guard, 2), "test", "the caller-label gap");
    assert_eq!(field(guard, 16), "filtered");
    assert_eq!(field(guard, 17), "-");

    // `test-macos` -> one subset row; an unrelated receipt stays untouched.
    let receipt = repo.join(".local/gate-receipts/macos-deadbeef");
    put(&receipt, "sentinel\n");
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "test-macos", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(all.len(), before + 1, "{all:?}");
    let mac = &all[before];
    check_row(mac);
    assert_eq!(field(mac, 2), "test-macos");
    assert_eq!(field(mac, 16), "subset");
    assert_eq!(field(mac, 17), "-");
    assert_eq!(read(&receipt), "sentinel\n");

    // `test-affected` (whole) -> two leaf rows, then its own labelled lane row.
    put(
        &base.join("selector-answer"),
        "version 1\nverdict whole\nreason no-selection worktree\ndoctests no\ncheck no\nend\n",
    );
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "test-affected", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(all.len(), before + 3, "{all:?}");
    assert_eq!(field(&all[before], 2), "rust-lint");
    assert_eq!(field(&all[before + 1], 2), "rust-fuzz-check");
    let affected = &all[before + 2];
    check_row(affected);
    assert_eq!(field(affected, 2), "test-affected");
    assert_eq!(field(affected, 16), "whole");
    assert_eq!(field(affected, 17), "40");
    assert!(stderr.contains("test-affected: green (whole)"), "{stderr}");
}

/// A red recipe appends its row and keeps its own exit status: nextest 7,
/// clippy 5 and taplo 3 through `rust-lint`.
#[test]
fn a_red_recipe_writes_its_row_and_keeps_its_exit_code() {
    let base = OwnedScratch::root("gate", "timings-red");
    let repo = fixture(&base);

    put(&base.join("nextest-exit"), "7\n");
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "rust-test", &[], &[]);
    assert!(
        matches!(outcome, ExitOutcome::Code(7)),
        "nextest's 7 is the lane's: {stderr}"
    );
    let all = rows(&repo);
    assert_eq!(all.len(), before + 1, "{all:?}");
    check_row(&all[before]);
    assert_eq!(field(&all[before], 5), "7");
    assert_eq!(field(&all[before], 17), "-", "no count from a red run");
    let _ = std::fs::remove_file(base.join("nextest-exit"));

    put(&base.join("clippy-exit"), "5\n");
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "rust-lint", &[], &[]);
    assert!(
        matches!(outcome, ExitOutcome::Code(5)),
        "clippy's 5 is the recipe's: {stderr}"
    );
    let all = rows(&repo);
    assert_eq!(all.len(), before + 1, "{all:?}");
    assert_eq!(field(&all[before], 5), "5");
    assert_eq!(field(&all[before], 2), "rust-lint");
    let _ = std::fs::remove_file(base.join("clippy-exit"));

    sh(&base.join("bin/taplo"), "exit 3\n");
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "rust-lint", &[], &[]);
    assert!(
        matches!(outcome, ExitOutcome::Code(3)),
        "taplo's 3 is the recipe's: {stderr}"
    );
    let all = rows(&repo);
    assert_eq!(all.len(), before + 1, "{all:?}");
    assert_eq!(field(&all[before], 5), "3");
}

/// A missing `.local` is created; an unwritable `.local`, a symlinked
/// `timings.tsv` and a symlinked `.local` are one note each, and the recipe
/// stays green and untouched.
#[test]
fn an_unwritable_or_symlinked_target_never_changes_the_recipe() {
    let base = OwnedScratch::root("gate", "timings-target");
    let repo = fixture(&base);
    let timings = repo.join(".local/timings.tsv");

    let _ = std::fs::remove_dir_all(repo.join(".local"));
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    assert_eq!(
        rows(&repo).len(),
        1,
        "a missing target is created: {stderr}"
    );

    let _ = std::fs::remove_file(&timings);
    mode(&repo.join(".local"), 0o555);
    let before = rows(&repo).len();
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    mode(&repo.join(".local"), 0o755);
    assert!(green(&outcome), "{stderr}");
    assert_eq!(
        rows(&repo).len(),
        before,
        "an unwritable target writes none"
    );
    assert!(
        stderr.contains("note: timings row not written:"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("Permission denied"),
        "the helper's own failure is one note: {stderr}"
    );

    let sentinel = base.join("sentinel.tsv");
    put(&sentinel, "sentinel\n");
    let _ = std::fs::remove_file(&timings);
    symlink(&sentinel, &timings).unwrap_or_else(|why| panic!("the symlink: {why}"));
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    assert_eq!(read(&sentinel), "sentinel\n", "never write through a link");
    assert!(
        stderr.contains("note: timings row not written:"),
        "{stderr}"
    );
    let _ = std::fs::remove_file(&timings);

    let target = base.join("local-target");
    std::fs::create_dir_all(&target).unwrap_or_else(|why| panic!("{why}"));
    std::fs::rename(repo.join(".local"), repo.join(".local.saved"))
        .unwrap_or_else(|why| panic!("{why}"));
    symlink(&target, repo.join(".local")).unwrap_or_else(|why| panic!("{why}"));
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    assert!(
        !target.join("timings.tsv").exists(),
        "a symlinked .local is never followed"
    );
    assert!(
        stderr.contains("note: timings row not written:"),
        "{stderr}"
    );
}

/// The row carries the derived class word, the override and no host, user or
/// home path. Derivation is pinned, not left to a human setup.
#[test]
fn a_row_never_names_the_host_user_or_home() {
    let base = OwnedScratch::root("gate", "timings-privacy");
    let repo = fixture(&base);
    let expected = derived_host_class(&base);
    assert!(
        expected == "unknown" || expected.starts_with("macos-") || expected.starts_with("linux-"),
        "the fixture derives a class word: {expected}"
    );

    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    let row = &all[0];
    check_row(row);
    assert_eq!(field(row, 10), expected, "the derived class word: {row}");
    let hostname = capture(&base, "hostname", &[]);
    let user = std::env::var("USER").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    // Compare whole fields, not substrings: a host or user named `ae`, `linux`,
    // `macos`, `clean` or `unknown` is a fixed row token, not a leak.
    let fields: Vec<&str> = row.split('\t').collect();
    let fixed = [
        "ae", "linux", "macos", "clean", "dirty", "unknown", "whole", "subset", "filtered", "test",
        "-", SCHEMA,
    ];
    for needle in [hostname.as_str(), user.as_str()] {
        if needle.is_empty() || fixed.contains(&needle) {
            continue;
        }
        assert!(
            !fields.iter().any(|value| *value == needle),
            "no field may be exactly {needle:?}: {row}"
        );
    }
    if home.len() > 1 && !fixed.contains(&home.as_str()) {
        assert!(
            !row.contains(&home),
            "the row must not name the home path {home:?}: {row}"
        );
    }
    assert!(
        !row.contains("/Users/") && !row.contains("/home/"),
        "no home path in the row: {row}"
    );

    put(&repo.join(".local/timings.host"), "test-box-a\n");
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(
        field(all.last().unwrap_or_else(|| panic!("a row")), 10),
        "test-box-a",
        "a valid override wins"
    );

    put(&repo.join(".local/timings.host"), "Bad Name!\n");
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(
        field(all.last().unwrap_or_else(|| panic!("a row")), 10),
        expected,
        "an invalid override falls back to the derivation"
    );
    let _ = std::fs::remove_file(repo.join(".local/timings.host"));

    sh(
        &base.join("bin/uname"),
        "case \"$1\" in -s) echo SunOS ;; -m) echo sparc ;; esac\n",
    );
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    let unknown = all.last().unwrap_or_else(|| panic!("a row"));
    assert_eq!(
        field(unknown, 10),
        "unknown",
        "unknown only when derivation fails"
    );
    assert_eq!(field(unknown, 8), "unknown", "the OS is not linux or macos");
    let _ = std::fs::remove_file(base.join("bin/uname"));
}

/// The main checkout the helper resolves, exactly as the helper finds it:
/// `git rev-parse --git-common-dir` from the current checkout, canonicalized,
/// with `.git` stripped. A linked worktree therefore returns the main checkout.
fn main_checkout(base: &Path) -> PathBuf {
    let common = git(&root(), base, &["rev-parse", "--git-common-dir"]);
    let common = common.trim();
    let path = if Path::new(common).is_absolute() {
        PathBuf::from(common)
    } else {
        root().join(common)
    };
    let path =
        std::fs::canonicalize(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
    if path.file_name().and_then(|name| name.to_str()) != Some(".git") {
        panic!("the common dir is not <checkout>/.git: {}", path.display());
    }
    path.parent()
        .unwrap_or_else(|| panic!("{} has no parent", path.display()))
        .to_path_buf()
}

/// Only the rows a `rust-deny` run appends: a parallel real run may append
/// other recipes between the two reads, and those are not ours to judge.
fn rust_deny_rows(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter(|line| line.split('\t').nth(2) == Some("rust-deny"))
        .map(str::to_owned)
        .collect()
}

/// `AE_TIMINGS=off` is the test seam: an instrumented recipe with the real
/// checkout as cwd writes nothing and leaves the main checkout's rust-deny rows
/// untouched, from a linked worktree too.
#[test]
fn ae_timings_off_writes_nothing_and_changes_nothing() {
    let base = OwnedScratch::root("gate", "timings-off");
    let _ = fixture(&base);
    let file = main_checkout(&base).join(".local/timings.tsv");
    let before = rust_deny_rows(&file);
    let (outcome, stderr) = just_run(&base, &root(), "rust-deny", &[], &[("AE_TIMINGS", "off")]);
    assert!(green(&outcome), "{stderr}");
    assert_eq!(
        rust_deny_rows(&file),
        before,
        "off leaves the main checkout's rust-deny rows untouched"
    );
    assert!(!stderr.contains("note: timings"), "off is silent: {stderr}");
}

/// The gate ledger keeps its pinned 8 fields and its numbers through the new
/// `rust-test` wrapper; an unrelated receipt stays byte-identical.
#[test]
fn the_gate_ledger_and_receipts_are_untouched() {
    let base = OwnedScratch::root("gate", "timings-ledger");
    let repo = fixture(&base);
    put(&base.join("report.xml"), &junit_report(40, 0.5, 120.0));
    let receipt = repo.join(".local/gate-receipts/macos-deadbeef");
    put(&receipt, "sentinel\n");

    let (outcome, stderr) = just_run(&base, &repo, "rust-test", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    assert!(
        !stderr.contains("note: timings"),
        "a green run is quiet: {stderr}"
    );
    let ledger = read(&repo.join(".local/gate-ledger.tsv"));
    assert_eq!(
        ledger.lines().next().unwrap_or_default(),
        "# utc\thead\ttree\tthreads\ttests\twall_s\ttest_s\tthread_s",
        "the ledger header is unchanged"
    );
    let data: Vec<&str> = ledger
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert_eq!(data.len(), 1, "{ledger}");
    let fields: Vec<&str> = data[0].split('\t').collect();
    assert_eq!(fields.len(), 8, "the ledger keeps its 8 fields: {ledger}");
    assert_eq!(
        &fields[3..],
        ["6", "40", "120.0", "410.0", "720.0"],
        "{ledger}"
    );
    assert_eq!(read(&receipt), "sentinel\n", "a receipt stays untouched");
    assert_eq!(
        std::fs::read_dir(repo.join(".local/gate-receipts"))
            .unwrap_or_else(|why| panic!("the receipts: {why}"))
            .count(),
        1,
        "the timings write creates no receipt"
    );
    let all = rows(&repo);
    assert_eq!(
        field(all.last().unwrap_or_else(|| panic!("a row")), 17),
        "40"
    );
}

/// The lane's default row (no caller label) still marks a filter as filtered.
#[test]
fn a_filtered_lane_run_marks_kind_filtered() {
    let base = OwnedScratch::root("gate", "timings-filtered");
    let repo = fixture(&base);
    let (outcome, stderr) = just_run(
        &base,
        &repo,
        "_tmux-isolated",
        &["test", "-E", "test(=x)"],
        &[],
    );
    assert!(green(&outcome), "{stderr}");
    let all = rows(&repo);
    assert_eq!(all.len(), 1, "{all:?}");
    check_row(&all[0]);
    assert_eq!(field(&all[0], 2), "test", "the default label");
    assert_eq!(field(&all[0], 16), "filtered");
    assert_eq!(field(&all[0], 17), "-");
}

/// Past the 4 MiB cap the old file is archived whole and a fresh file starts
/// with one header and the new row.
#[test]
fn the_file_rotates_past_its_cap() {
    let base = OwnedScratch::root("gate", "timings-rotate");
    let repo = fixture(&base);
    let old = format!("{HEADER}\n{}", "x".repeat(4_194_304));
    put(&repo.join(".local/timings.tsv"), &old);
    let (outcome, stderr) = just_run(&base, &repo, "rust-deny", &[], &[]);
    assert!(green(&outcome), "{stderr}");
    assert_eq!(
        read(&repo.join(".local/timings.old.tsv")),
        old,
        "the archive is the old file, whole"
    );
    assert_eq!(header(&repo), HEADER, "a fresh file starts with one header");
    let all = rows(&repo);
    assert_eq!(all.len(), 1, "the new row only");
    check_row(&all[0]);
}

/// Four concurrent writers with the real helper text keep whole lines.
#[test]
fn two_concurrent_writers_keep_whole_lines() {
    let base = OwnedScratch::root("gate", "timings-race");
    let repo = fixture(&base);
    let justfile = read(&root().join("justfile"));
    let body = justfile_variable(&justfile, "TIMINGS");
    assert!(!body.is_empty(), "the TIMINGS helper exists");
    let script = format!(
        "{body}\n\
         w() {{ local i=0; while (( i < 25 )); do timings_begin probe; timings_write 0; i=$((i + 1)); done; }}\n\
         w 1 & w 2 & w 3 & w 4 & wait\n"
    );
    let run = Invocation::new("bash")
        .env_cleared()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .arg("-c")
        .arg(script);
    let done = raw::run(&run, &repo, &base.join("out"), &base.join("err"))
        .unwrap_or_else(|why| panic!("the writers run: {why}"));
    assert!(green(&done.outcome()), "{}", read(&base.join("err")));
    let all = rows(&repo);
    assert_eq!(all.len(), 100, "four writers x 25 whole rows");
    for row in &all {
        check_row(row);
        assert_eq!(field(row, 2), "probe");
    }
    assert_eq!(header(&repo), HEADER, "one header, never rewritten");
    assert_eq!(
        text(&repo)
            .lines()
            .filter(|line| line.starts_with('#'))
            .count(),
        1,
        "exactly one header line"
    );
}

/// The structural half: the instrumented set, the labels and the named gap.
#[test]
fn the_instrumented_set_is_pinned() {
    let justfile = read(&root().join("justfile"));
    assert!(
        !justfile_variable(&justfile, "TIMINGS").is_empty(),
        "TIMINGS is one shared helper text"
    );
    for recipe in ["rust-lint", "rust-fuzz-check", "rust-deny"] {
        let text = recipe_text(&justfile, &format!("{recipe}:")).join("\n");
        assert!(
            text.contains("{{ TIMINGS }}"),
            "{recipe} includes the helper"
        );
        assert!(
            text.contains(&format!("timings_begin {recipe}")),
            "{recipe} names itself"
        );
        assert!(text.contains("timings_trap"), "{recipe} installs the trap");
    }
    // The named gap: their final exec hides the exit from an EXIT trap, so
    // slice 1 leaves them byte-for-byte out of the helper.
    for recipe in ["rust-fmt-check", "lint", "format-check"] {
        let text = recipe_text(&justfile, &format!("{recipe}:")).join("\n");
        assert!(
            !text.contains("TIMINGS"),
            "{recipe} is out of slice 1, not instrumented"
        );
        assert!(
            text.contains("exec "),
            "{recipe} keeps its exec and its #340 behaviour"
        );
    }
    let lane = recipe_text(&justfile, "_tmux-isolated lane *args:").join("\n");
    assert!(
        lane.contains("{{ TIMINGS }}"),
        "the lane includes the helper"
    );
    assert!(
        lane.contains("timings_begin \"${AE_TIMINGS_RECIPE:-test}\""),
        "the lane reads its caller label with the test fallback"
    );
    assert!(
        lane.contains("timings_write \"$status\""),
        "the lane writes from its existing cleanup trap"
    );
    let rust_test = recipe_text(&justfile, "rust-test:").join(" ");
    assert_eq!(
        rust_test, "exec just _tmux-isolated test",
        "rust-test keeps its pinned body"
    );
    for (header, prefix) in [
        ("guards:", "exec just _tmux-isolated test --test it -E '"),
        ("_pre-test:", "exec just _tmux-isolated test -E '"),
    ] {
        let text = recipe_text(&justfile, header).join(" ");
        assert!(
            text.starts_with(prefix),
            "{header} keeps its pinned body: {text}"
        );
    }
    for header in ["rust-test:", "guards:", "_pre-test:"] {
        let text = recipe_text(&justfile, header).join("\n");
        assert!(
            !text.contains("AE_TIMINGS"),
            "{header} must not carry a label: its text is pinned"
        );
    }
    let mac = recipe_text(&justfile, "test-macos *args:").join("\n");
    assert!(
        mac.contains("AE_TIMINGS_RECIPE=test-macos") && mac.contains("AE_TIMINGS_KIND=subset"),
        "test-macos labels the lane subset; its body is not pinned"
    );
    let affected = recipe_text(&justfile, "test-affected *args:").join("\n");
    assert!(
        affected.contains("export AE_TIMINGS_RECIPE=test-affected"),
        "test-affected owns its label"
    );
    assert!(
        affected.contains("AE_TIMINGS_KIND=whole") && affected.contains("AE_TIMINGS_KIND=subset"),
        "test-affected marks its verdict"
    );
    for alias in ["test:", "check:", "rust-check:"] {
        let text = recipe_text(&justfile, alias).join("\n");
        assert!(
            !text.contains("TIMINGS"),
            "{alias} is dependency-only and appends no row"
        );
    }
}
