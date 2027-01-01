//! Acceptance for the directory-based release recipes. The actual justfile
//! runs in a disposable checkout. Only external tools and time are fixtures.
#![allow(
    clippy::expect_used,
    reason = "Scratch fixture failures name the failed test precondition."
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::{read, root, run_in, run_in_env};
use crate::cli::OwnedScratch;

const OLD: &str = "2026.11.9";
const NEW: &str = "2026.12.1";
const BRANCH: &str = "release-candidate-v2026.12.1";
const HEADING: &str = "## [v2026.12.1] - 2026-12-02";
const PRIOR: &str = "## [v2026.11.9] - 2026-11-27";
const EARLIER: &str = "## [v2026.10.2] - 2026-10-10";
const PROOF_A: &str = "Release proof: hp whole receipt of 1111111111111111111111111111111111111111";
const PROOF_B: &str = "Release proof: hp whole receipt of 2222222222222222222222222222222222222222";
const INSTALL: &[u8] = b"#!/bin/sh\nprintf '%s\\n' fixture-install\n";
const DARWIN: &str = "darwin-arm64";
const LINUX: &str = "linux-x86_64-musl";
const PATHS: [&str; 6] = [
    "CHANGELOG.md",
    "Cargo.lock",
    "Cargo.toml",
    "README.md",
    "docs/index.md",
    "fuzz/Cargo.lock",
];

fn put(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::write(path, bytes).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
}

fn executable(path: &Path, script: &str) {
    put(path, script);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("fixture executable");
}

fn passed((code, out, err): (i32, String, String)) -> String {
    assert_eq!(code, 0, "{out}{err}");
    out
}

fn refused(recipe: &str, description: &str, (code, out, err): (i32, String, String)) -> String {
    let prefix = format!("{recipe}: refused: ");
    assert_eq!(code, 1, "{description}: {out}{err}");
    let log = format!("{out}{err}");
    assert_eq!(
        log.lines().filter(|line| line.starts_with(&prefix)).count(),
        1,
        "{description}: {log}",
    );
    log
}

fn pin(source: &str, name: &str) -> String {
    let start = format!("{name} := \"");
    source
        .lines()
        .find_map(|line| line.strip_prefix(&start)?.strip_suffix('"'))
        .unwrap_or_else(|| panic!("missing {name}"))
        .to_owned()
}

fn package(v: &str) -> String {
    format!("[package]\nname = \"ae\"\nversion = \"{v}\"\n")
}

fn lockfile(v: &str) -> String {
    format!(
        "version = 4\n\n[[package]]\nname = \"ae\"\nversion = \"{v}\"\n\n[[package]]\nname = \"example\"\nversion = \"1.2.3\"\n"
    )
}

fn badge(v: &str) -> String {
    format!(
        "[![Release: {v}](https://img.shields.io/badge/release-{v}-blue.svg)](https://github.com/clemens33/ae/releases)\n"
    )
}

fn previous_log() -> String {
    format!(
        "# Changelog\n\n{PRIOR}\n{PROOF_A}\n- Prior change.\n\n{EARLIER}\n{PROOF_B}\n- Earlier change.\n"
    )
}

struct Fixture {
    home: OwnedScratch,
    repo: PathBuf,
    bin: PathBuf,
    path: String,
    proof: PathBuf,
    archives: PathBuf,
    parent: String,
    tree: String,
    just_pin: String,
    cliff_pin: String,
    nextest_pin: String,
    musl_cc: String,
}

impl Fixture {
    #[allow(
        clippy::too_many_lines,
        reason = "The checkout fixture keeps each tool override beside its setup."
    )]
    fn new(name: &str) -> Self {
        let home = OwnedScratch::root("gate", name);
        let (repo, bin, proof, archives) = (
            home.join("checkout"),
            home.join("bin"),
            home.join("proof"),
            home.join("archives"),
        );
        for dir in [
            repo.join("docs"),
            repo.join("fuzz"),
            repo.join(".config"),
            home.join("io"),
            home.join("tmp"),
            bin.clone(),
            proof.join("suite"),
            proof.join("mac"),
            archives.clone(),
        ] {
            fs::create_dir_all(dir).expect("scratch directory");
        }
        let source = read(&root().join("justfile"));
        put(&repo.join("justfile"), &source);
        put(&repo.join(".gitignore"), "/dist/\n/.local/\n");
        put(&repo.join("install"), INSTALL);
        put(
            &repo.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.97.1\"\n",
        );
        put(&repo.join(".config/macos-subset"), "unit\n");
        put(&repo.join("CHANGELOG.md"), previous_log());
        let base_path = std::env::var("PATH").expect("test PATH");
        let path = format!("{}:{base_path}", bin.display());
        let actual_just = passed(run_in(&home, &repo, "just", &["--version"]));
        let mut f = Self {
            home,
            repo,
            bin,
            path,
            proof,
            archives,
            parent: String::new(),
            tree: String::new(),
            just_pin: super::release_tool_pins::fixture_just_pin(&actual_just),
            cliff_pin: pin(&source, "GIT_CLIFF_VERSION"),
            nextest_pin: pin(&source, "NEXTEST_VERSION"),
            musl_cc: pin(&source, "RUST_MUSL_CC"),
        };
        f.write_version(OLD);
        let real_date = passed(run_in(&f.home, &f.repo, "sh", &["-c", "command -v date"]));
        // Release-verify needs Perl. Reuse it for fixture checksums and the HEAD-move shim.
        let real_perl = passed(run_in(&f.home, &f.repo, "sh", &["-c", "command -v perl"]));
        let real_git = passed(run_in(&f.home, &f.repo, "sh", &["-c", "command -v git"]));
        let real_mktemp = passed(run_in(&f.home, &f.repo, "sh", &["-c", "command -v mktemp"]));
        for (name, value) in [
            ("real-perl", real_perl),
            ("real-git", real_git),
            ("real-date", real_date),
            ("real-mktemp", real_mktemp),
        ] {
            let path = value.trim().replace('\'', "'\\''");
            executable(
                &f.bin.join(name),
                &format!("#!/bin/sh\nexec '{path}' \"$@\"\n"),
            );
        }
        executable(
            &f.bin.join("date"),
            r#"#!/bin/sh
case "$*" in
    '-u +%Y') echo 2026 ;;
    '-u +%m') echo 12 ;;
    '-u +%s') echo 1796212800 ;;
    *) exec real-date "$@" ;;
esac
"#,
        );
        // Witness of every path that a recipe gets from `mktemp`; it sees no other creation, such as `mkdir`.
        // macOS `mktemp -d` ignores TMPDIR and makes its folder in the per-user temporary directory, outside
        // the fixture's registered root, so a leak there neither shows in the files of the fixture's TMPDIR
        // nor goes with the fixture. The bare form therefore gets an explicit template under TMPDIR, which
        // both mktemp flavours honour. The recipe's own removal stays what is under test. The shim writes
        // down `d` (folder) or `f` (file), a blank and the absolute path of each path it returned. A record
        // that cannot be written fails the call, so no half record can satisfy the witness.
        executable(
            &f.bin.join("mktemp"),
            r#"#!/bin/sh
if [ "$#" -eq 0 ]; then
    set -- "$TMPDIR/tmp.XXXXXXXX"
elif [ "$#" -eq 1 ] && [ "$1" = -d ]; then
    set -- -d "$TMPDIR/tmp.XXXXXXXX"
fi
made="$(real-mktemp "$@")" || exit $?
case "$made" in
    /*) full="$made" ;;
    *) full="$PWD/$made" ;;
esac
if [ -d "$full" ]; then kind=d; else kind=f; fi
printf '%s %s\n' "$kind" "$full" >>"$SPEC_HOME/mktemp-made" || exit $?
printf '%s\n' "$made"
"#,
        );
        executable(
            &f.bin.join("hostname"),
            "#!/bin/sh\nprintf '%s\\n' fixture-publisher\n",
        );
        executable(
            &f.bin.join("pmset"),
            "#!/bin/sh\nprintf '%s\\n' 'InternalBattery simulated'\n",
        );
        executable(
            &f.bin.join("gh"),
            "#!/bin/sh\nprintf '%s\\n' unexpected-gh >>\"$SPEC_EFFECTS\"\nexit 90\n",
        );
        executable(
            &f.bin.join("cargo"),
            "#!/bin/sh\nprintf '%s\\n' unexpected-cargo >>\"$SPEC_EFFECTS\"\nexit 90\n",
        );
        executable(
            &f.bin.join("git"),
            r#"#!/bin/sh
case "$1" in
    push|tag)
        [ "$1:$2" = tag:--list ] || { printf '%s\n' "unexpected-$1" >>"$SPEC_EFFECTS"; exit 91; }
        ;;
esac
exec real-git "$@"
"#,
        );
        executable(
            &f.bin.join("perl"),
            r#"#!/bin/sh
if [ "$SPEC_MOVE_VERIFY" = yes ] && [ ! -e "$SPEC_HOME/moved" ]; then
    : >"$SPEC_HOME/moved"
    real-git -C "$SPEC_CHECKOUT" commit --allow-empty -qm 'fixture concurrent move' || exit 92
fi
exec real-perl "$@"
"#,
        );
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["config", "user.name", "Release Fixture"]);
        f.git(&["config", "user.email", "fixture@example.invalid"]);
        f.git(&["config", "core.hooksPath", "/dev/null"]);
        f.git(&["config", "commit.gpgsign", "false"]);
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "fixture parent"]);
        f.parent = f.git(&["rev-parse", "HEAD"]);
        f.tree = f.git(&["rev-parse", "HEAD^{tree}"]);
        let origin = f.home.join("origin.git");
        passed(f.cmd(
            "git",
            &[
                "clone",
                "-q",
                "--bare",
                f.repo.to_str().expect("path"),
                origin.to_str().expect("path"),
            ],
            &[],
        ));
        f.git(&["remote", "add", "origin", origin.to_str().expect("path")]);
        fs::create_dir(f.repo.join(".local")).expect("opt-in marker directory");
        put(&f.repo.join(".local/build-host-refuse"), "");
        f.write_proofs();
        f.install_cliff(0);
        f
    }

    fn cmd(&self, exe: &str, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
        let effects = self.home.join("effects");
        let tmp = self.home.join("tmp");
        let mut env = vec![
            ("PATH", self.path.as_str()),
            ("GIT_ALLOW_PROTOCOL", "file"),
            ("TMPDIR", tmp.to_str().expect("tmp path")),
            ("GIT_REMOTE", "origin"),
            ("SPEC_HOME", self.home.to_str().expect("scratch path")),
            ("SPEC_CHECKOUT", self.repo.to_str().expect("checkout path")),
            ("SPEC_EFFECTS", effects.to_str().expect("effect log path")),
            ("SPEC_MOVE_VERIFY", "no"),
            ("AE_ALLOW_MACBOOK_BUILD", "0"),
        ];
        env.extend_from_slice(extra);
        run_in_env(&self.home, &self.repo, exe, args, &env)
    }

    fn git(&self, args: &[&str]) -> String {
        passed(self.cmd("git", args, &[])).trim().to_owned()
    }

    fn just(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let mut actual = vec![self.just_pin.as_str()];
        actual.extend_from_slice(args);
        self.cmd("just", &actual, env)
    }

    fn checksum(&self, path: &Path) -> String {
        passed(self.cmd(
            "real-perl",
            &[
                "-MDigest::SHA",
                "-e",
                "print Digest::SHA->new(256)->addfile($ARGV[0], 'b')->hexdigest",
                path.to_str().expect("checksum path"),
            ],
            &[],
        ))
    }

    fn write_version(&self, version: &str) {
        put(&self.repo.join("Cargo.toml"), package(version));
        for path in ["Cargo.lock", "fuzz/Cargo.lock"] {
            put(&self.repo.join(path), lockfile(version));
        }
        for path in ["README.md", "docs/index.md"] {
            put(&self.repo.join(path), badge(version));
        }
    }

    fn proof_line(&self) -> String {
        format!("Release proof: hp whole receipt of {}", self.tree)
    }

    fn receipts(&self) -> (String, String) {
        let head = &self.parent;
        let tree = &self.tree;
        let pin_hash = self.checksum(&self.repo.join("rust-toolchain.toml"));
        let lock_hash = self.checksum(&self.repo.join("Cargo.lock"));
        let subset = self.checksum(&self.repo.join(".config/macos-subset"));
        let harness = [
            "claude", "codex", "gemini", "agy", "grok", "muse", "opencode",
        ]
        .map(|name| format!("{name}=absent"))
        .join(";");
        let inventory = "a".repeat(64);
        let nextest = &self.nextest_pin;
        let time = "2026-12-02T11:59:00Z";
        (
            format!(
                "version=1\ntree={tree}\nhead={head}\nlock_hash={lock_hash}\ntoolchain_pin={pin_hash}\n\
         rustc=rustc 1.97.1 (aaaaaaaaa 2026-07-01)\nnextest=cargo-nextest {nextest}\ntmux=tmux 3.7b\n\
         harness={harness}\ninventory={inventory}\ninventory_count=9\nscratch=fixture\nhost=fixture-suite\ntime={time}\n"
            ),
            format!(
                "kind=macos-subset\nversion=1\ntree={tree}\nhead={head}\nhost=fixture-mac\nos=Darwin\narch=arm64\n\
         tmux=tmux 3.7b\nsubset_hash={subset}\ntoolchain_pin={pin_hash}\ntime={time}\n"
            ),
        )
    }

    fn write_proofs(&self) {
        let (suite, mac) = self.receipts();
        for (half, receipt) in [("suite", suite), ("mac", mac)] {
            put(&self.proof.join(half).join("receipt"), receipt);
            put(
                &self.proof.join(half).join("host"),
                format!("fixture-{half}\n"),
            );
        }
    }

    fn install_cliff(&self, version_rc: u8) {
        executable(
            &self.bin.join("git-cliff"),
            &format!(
                r#"#!/bin/sh
if [ "$1" = --version ]; then printf '%s\n' 'git-cliff {pin}'; exit {version_rc}; fi
case "$*" in
    *' -o CHANGELOG.md'*)
        if [ "$SPEC_EXTRA" = yes ]; then printf '%s\n' retained >unexpected-file; fi
        if [ "$SPEC_MOVE_PREPARE" = yes ]; then real-git -C "$SPEC_CHECKOUT" commit --allow-empty -qm 'fixture concurrent move' || exit 92; fi
        if [ "$SPEC_MISSING_HEADING" = yes ]; then cat "$SPEC_HOME/cliff-missing" >CHANGELOG.md
        else cat "$SPEC_HOME/cliff-log" >CHANGELOG.md; fi
        ;;
    *' --unreleased '*) printf '%s\n' '{HEADING}' '- New change.' ;;
    *) exit 93 ;;
esac
"#,
                pin = self.cliff_pin
            ),
        );
        put(
            &self.home.join("cliff-log"),
            format!(
                "# Changelog\n\n{HEADING}\n- New change.\n\n{PRIOR}\n- Prior change.\n\n{EARLIER}\n- Earlier change.\n"
            ),
        );
        put(
            &self.home.join("cliff-missing"),
            format!("# Changelog\n\n{HEADING}\n- New change.\n\n{PRIOR}\n- Prior change.\n"),
        );
    }

    fn prepare(&self, extra: &[(&str, &str)]) -> (i32, String, String) {
        self.just(
            &[
                "release-prepare",
                &format!("proof={}", self.proof.display()),
            ],
            extra,
        )
    }

    fn verify(&self, extra: &[(&str, &str)]) -> (i32, String, String) {
        self.just(
            &[
                "release-verify",
                &format!("bundles={}", self.archives.display()),
            ],
            extra,
        )
    }

    fn no_external_effect(&self) {
        assert!(
            !self.home.join("effects").exists(),
            "no cargo, push, tag or GitHub call"
        );
        assert!(self.git(&["tag", "--list"]).is_empty());
        assert_eq!(
            self.git(&["ls-remote", "--heads", "origin"]),
            format!("{}\trefs/heads/main", self.parent)
        );
    }

    fn no_candidate(&self) {
        assert!(self.git(&["branch", "--list", BRANCH]).is_empty());
    }

    /// Forget what the `mktemp` shim wrote down, before the call that is observed.
    fn forget_made(&self) {
        if let Err(err) = fs::remove_file(self.home.join("mktemp-made")) {
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::NotFound,
                "clear the mktemp record: {err}"
            );
        }
    }

    /// Every temporary file or folder that the call since `forget_made` created is gone. The record is the
    /// shim's witness, so the check holds on every platform. A record without a folder fails too: it would
    /// mean that nothing was observed. Only a missing path counts as gone; any other error leaves the
    /// result unknown and fails.
    fn made_is_gone(&self, what: &str) {
        let record = match fs::read_to_string(self.home.join("mktemp-made")) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => panic!("{what}: read the mktemp record: {err}"),
        };
        let made: Vec<(&str, &str)> = record
            .lines()
            .map(|line| {
                line.split_once(' ')
                    .expect("kind and path in a record line")
            })
            .collect();
        assert!(
            made.iter().any(|(kind, _)| *kind == "d"),
            "{what}: the recipe made no temporary folder, so no cleanup was observed: {record:?}"
        );
        let mut left = Vec::new();
        for (_, path) in made {
            match fs::symlink_metadata(path) {
                Ok(_) => left.push(path),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => panic!("{what}: cannot tell whether {path} is gone: {err}"),
            }
        }
        assert!(left.is_empty(), "{what} left scratch behind: {left:?}");
    }

    fn one_worktree(&self) {
        assert_eq!(
            self.git(&["worktree", "list", "--porcelain"])
                .lines()
                .filter(|line| line.starts_with("worktree "))
                .count(),
            1
        );
    }

    fn make_b(&self, subject: &str) -> String {
        self.write_version(NEW);
        put(
            &self.repo.join("CHANGELOG.md"),
            format!(
                "# Changelog\n\n{HEADING}\n{}\n- New change.\n\n{}",
                self.proof_line(),
                previous_log()
                    .split_once("\n\n")
                    .expect("changelog prelude")
                    .1
            ),
        );
        let mut add = vec!["add", "--"];
        add.extend(PATHS);
        self.git(&add);
        self.git(&["commit", "-qm", subject]);
        self.git(&["rev-parse", "HEAD"])
    }
}

#[test]
fn release_prepare_preserves_the_checkout_and_every_prior_proof() {
    let f = Fixture::new("relprep-good");
    let index = f.git(&["write-tree"]);
    // The marker and simulated battery would refuse a build lane in this checkout.
    let (rc, _, err) = f.just(&["_build-host"], &[]);
    assert_eq!(rc, 1);
    assert!(err.contains("build-host: refused:"), "{err}");
    passed(f.prepare(&[]));
    let b = f.git(&["rev-parse", BRANCH]);
    assert_eq!(
        f.git(&["rev-list", "--parents", "-n1", &b]),
        format!("{b} {}", f.parent)
    );
    assert_eq!(
        f.git(&["show", "-s", "--format=%s", &b]),
        format!("chore(release): v{NEW}")
    );
    assert_eq!(
        f.git(&["diff", "--name-only", &f.parent, &b])
            .lines()
            .collect::<Vec<_>>(),
        PATHS
    );
    for line in f.git(&["diff", "--raw", &f.parent, &b]).lines() {
        assert!(line.starts_with(":100644 100644 "), "{line}");
    }
    for (name, expected) in [
        ("Cargo.toml", package(NEW)),
        ("Cargo.lock", lockfile(NEW)),
        ("fuzz/Cargo.lock", lockfile(NEW)),
        ("README.md", badge(NEW)),
        ("docs/index.md", badge(NEW)),
    ] {
        assert_eq!(
            f.git(&["show", &format!("{b}:{name}")]),
            expected.trim_end()
        );
    }
    let log = f.git(&["show", &format!("{b}:CHANGELOG.md")]);
    let proof = f.proof_line();
    for (heading, line) in [
        (HEADING, proof.as_str()),
        (PRIOR, PROOF_A),
        (EARLIER, PROOF_B),
    ] {
        assert!(log.contains(&format!("{heading}\n{line}\n")), "{log}");
    }
    let notes = read(&f.repo.join(format!("dist/RELEASE_NOTES-{b}.md")));
    assert_eq!(notes.lines().next(), Some(proof.as_str()));
    assert_eq!(f.git(&["rev-parse", "HEAD"]), f.parent);
    assert_eq!(f.git(&["write-tree"]), index);
    assert!(f.git(&["status", "--porcelain"]).is_empty());
    f.one_worktree();
    f.no_external_effect();
}

#[test]
fn release_prepare_refuses_a_git_cliff_probe_that_prints_the_pin_and_exits_3() {
    let f = Fixture::new("relprep-cliff-status");
    f.install_cliff(3);
    let log = refused(
        "release-prepare",
        "pinned text is insufficient",
        f.prepare(&[]),
    );
    assert!(log.contains("git-cliff"), "{log}");
    f.no_candidate();
    f.one_worktree();
    f.no_external_effect();
}

#[test]
fn release_prepare_refuses_substituted_and_stale_receipts() {
    let f = Fixture::new("relprep-receipt-matrix");
    let wrong = "1".repeat(40);
    let wrong_hash = "1".repeat(64);
    let cases = [
        ("suite", "tree", wrong.as_str()),
        ("suite", "head", wrong.as_str()),
        ("suite", "lock_hash", wrong_hash.as_str()),
        ("suite", "toolchain_pin", wrong_hash.as_str()),
        ("mac", "subset_hash", wrong_hash.as_str()),
        ("suite", "nextest", "cargo-nextest 0.1.0"),
        ("suite", "rustc", "rustc 1.1.0 (aaaaaaaaa 2026-07-01)"),
        ("suite", "host", "fixture-other"),
        ("suite", "harness", "invalid"),
        ("suite", "time", "2026-11-30T12:00:00Z"),
        ("suite", "time", "2026-12-02T12:05:01Z"),
        ("mac", "time", "2026-12-02T12:00:01Z"),
    ];
    for (half, key, wrong_value) in cases {
        f.write_proofs();
        let receipt = f.proof.join(half).join("receipt");
        let changed = read(&receipt)
            .lines()
            .map(|line| {
                if line.starts_with(&format!("{key}=")) {
                    format!("{key}={wrong_value}\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect::<String>();
        put(&receipt, changed);
        refused("release-prepare", key, f.prepare(&[]));
        f.no_candidate();
        f.one_worktree();
    }
    let suite = f.proof.join("suite/receipt");
    let mac = f.proof.join("mac/receipt");
    f.write_proofs();
    fs::remove_file(&mac).expect("remove fixture receipt");
    refused("release-prepare", "missing receipt", f.prepare(&[]));
    symlink(&suite, &mac).expect("linked fixture receipt");
    refused("release-prepare", "linked receipt", f.prepare(&[]));
    fs::remove_file(&mac).expect("remove fixture link");
    put(&mac, "a".repeat(8193));
    refused("release-prepare", "oversized receipt", f.prepare(&[]));
    f.write_proofs();
    put(&f.proof.join("suite/host"), "fixture-publisher\n");
    refused("release-prepare", "local host", f.prepare(&[]));
    f.no_candidate();
    f.one_worktree();
    assert_eq!(f.git(&["rev-parse", "HEAD"]), f.parent);
    f.no_external_effect();
}

#[test]
fn release_prepare_refuses_a_lost_heading_dirty_checkout_and_existing_branch() {
    let f = Fixture::new("relprep-reject");
    refused(
        "release-prepare",
        "historical heading missing",
        f.prepare(&[("SPEC_MISSING_HEADING", "yes")]),
    );
    f.one_worktree();
    f.no_candidate();
    let dirty = f.repo.join("untracked");
    put(&dirty, "caller-owned");
    refused("release-prepare", "dirty checkout", f.prepare(&[]));
    assert_eq!(read(&dirty), "caller-owned");
    fs::remove_file(dirty).expect("remove fixture file");
    f.git(&["branch", BRANCH]);
    refused("release-prepare", "branch already exists", f.prepare(&[]));
    assert_eq!(f.git(&["rev-parse", BRANCH]), f.parent);
    f.one_worktree();
    f.no_external_effect();
}

#[test]
fn release_prepare_retains_an_unexpected_file_and_names_its_worktree() {
    let f = Fixture::new("relprep-retain");
    let log = refused(
        "release-prepare",
        "unexpected file",
        f.prepare(&[("SPEC_EXTRA", "yes")]),
    );
    let trees = f.git(&["worktree", "list", "--porcelain"]);
    let private = trees
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .find(|path| f.repo.canonicalize().expect("caller path").as_path() != Path::new(path))
        .expect("the worktree with the unexpected file");
    let kept = Path::new(private).join("unexpected-file");
    assert_eq!(read(&kept), "retained\n");
    assert!(log.contains(private), "{log}");
    fs::remove_file(kept).expect("remove this test's unexpected file");
    f.git(&["worktree", "remove", private]);
    f.no_candidate();
    f.one_worktree();
}

#[derive(Clone, Copy)]
enum Archive {
    Valid,
    Link,
    Special,
    Extended,
    Owner,
    Mode,
    Duplicate,
    OmitInstall,
    TarTail,
    GzipTail,
    WrongInstall,
    WrongPlatform,
    WrongVersion,
    LeadingDigit,
    TrailingDigit,
    PrivatePath,
    RootHomePath,
}

fn archive_name(platform: &str) -> String {
    format!("ae-{NEW}-{platform}.tar.gz")
}

fn octal(field: &mut [u8], value: usize) {
    let len = field.len();
    let text = format!("{value:0width$o}", width = len - 1);
    field[..len - 1].copy_from_slice(text.as_bytes());
}

fn member(tar: &mut Vec<u8>, name: &str, body: &[u8], kind: u8, mode: usize, uid: usize) {
    let mut h = [0_u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    octal(&mut h[100..108], mode);
    octal(&mut h[108..116], uid);
    octal(&mut h[116..124], 0);
    octal(&mut h[124..136], body.len());
    octal(&mut h[136..148], 0);
    h[148..156].fill(b' ');
    h[156] = kind;
    if kind == b'2' {
        h[157..161].copy_from_slice(b"file");
    }
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[265..269].copy_from_slice(b"root");
    h[297..301].copy_from_slice(b"root");
    let sum = h.iter().map(|b| usize::from(*b)).sum::<usize>();
    h[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
    h[154] = 0;
    tar.extend(h);
    tar.extend(body);
    tar.resize(tar.len().next_multiple_of(512), 0);
}

impl Fixture {
    #[allow(
        clippy::too_many_lines,
        reason = "The fixture assembles the valid archive and its single-defect variants together."
    )]
    fn archive(&self, platform: &str, kind: Archive) {
        let installed = if matches!(kind, Archive::WrongInstall) {
            b"other-install\n".as_slice()
        } else {
            INSTALL
        };
        let darwin = (platform == DARWIN) ^ matches!(kind, Archive::WrongPlatform);
        let mut core = if darwin {
            vec![0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0, 0, 1]
        } else {
            let mut elf = vec![0_u8; 64];
            elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
            elf[18] = 62;
            elf
        };
        let version = match kind {
            Archive::WrongVersion => OLD.to_owned(),
            Archive::LeadingDigit => format!("1{NEW}"),
            Archive::TrailingDigit => format!("{NEW}0"),
            _ => NEW.to_owned(),
        };
        core.extend(version.as_bytes());
        match kind {
            Archive::PrivatePath => core.extend(b" /home/fixture-user/path"),
            Archive::RootHomePath => core.extend(b" /root/.cargo/registry/src/example/file.rs"),
            _ => {}
        }
        let core_path = self.home.join("core-bytes");
        let install_path = self.home.join("install-bytes");
        put(&core_path, &core);
        put(&install_path, installed);
        let sums = format!(
            "{}  ae-core\n{}  install\n",
            self.checksum(&core_path),
            self.checksum(&install_path)
        );
        let base = format!("ae-{NEW}-{platform}");
        let mut tar = Vec::new();
        if matches!(kind, Archive::Extended) {
            member(&mut tar, "PaxHeader", b"16 comment=test\n", b'x', 0o444, 0);
        }
        let uid = usize::from(matches!(kind, Archive::Owner));
        member(&mut tar, &format!("{base}/"), &[], b'5', 0o555, uid);
        let core_kind = match kind {
            Archive::Link => b'2',
            Archive::Special => b'6',
            _ => b'0',
        };
        let mode = if matches!(kind, Archive::Mode) {
            0o777
        } else {
            0o555
        };
        member(
            &mut tar,
            &format!("{base}/ae-core"),
            &core,
            core_kind,
            mode,
            0,
        );
        if !matches!(kind, Archive::OmitInstall) {
            member(
                &mut tar,
                &format!("{base}/install"),
                installed,
                b'0',
                0o555,
                0,
            );
        }
        if matches!(kind, Archive::Duplicate) {
            member(
                &mut tar,
                &format!("{base}/install"),
                installed,
                b'0',
                0o555,
                0,
            );
        }
        member(
            &mut tar,
            &format!("{base}/SHA256SUMS"),
            sums.as_bytes(),
            b'0',
            0o444,
            0,
        );
        tar.resize(tar.len() + 1024, 0);
        if matches!(kind, Archive::TarTail) {
            tar.extend(b"junk after the tar terminator");
        }
        let uncompressed = self.home.join("fixture.tar");
        put(&uncompressed, tar);
        let archive = self.archives.join(archive_name(platform));
        passed(self.cmd(
            "sh",
            &[
                "-c",
                "gzip -nc \"$1\" >\"$2\"",
                "sh",
                uncompressed.to_str().expect("tar path"),
                archive.to_str().expect("archive path"),
            ],
            &[],
        ));
        if matches!(kind, Archive::GzipTail) {
            let mut bytes = fs::read(&archive).expect("compressed bytes");
            bytes.extend(b"junk after the gzip trailer");
            put(&archive, bytes);
        }
    }

    fn manifest(&self, commit: &str, tree: &str) -> String {
        let mut sums = String::new();
        for platform in [DARWIN, LINUX] {
            let name = archive_name(platform);
            sums.push_str(&self.checksum(&self.archives.join(&name)));
            sums.push_str("  ");
            sums.push_str(&name);
            sums.push('\n');
        }
        put(
            &self.archives.join("manifest"),
            format!("commit={commit}\ntree={tree}\n{sums}"),
        );
        sums
    }
}

#[test]
fn release_verify_matches_the_exact_commit_and_preserves_a_failed_output() {
    let f = Fixture::new("relverify-binding");
    f.archive(DARWIN, Archive::Valid);
    f.archive(LINUX, Archive::Valid);
    f.manifest(&f.parent, &f.tree);
    refused(
        "release-verify",
        "HEAD is not a release commit",
        f.verify(&[]),
    );
    assert!(!f.archives.join("SHA256SUMS").exists());
    let b = f.make_b(&format!("chore(release): v{NEW}"));
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    f.archive(DARWIN, Archive::Valid);
    f.archive(LINUX, Archive::Valid);
    let sums = f.manifest(&b, &tree);
    let output = f.archives.join("SHA256SUMS");
    let external = f.home.join("existing-sums");
    put(&external, "outside sentinel\n");
    symlink(&external, &output).expect("existing output link");
    passed(f.verify(&[]));
    assert_eq!(read(&output), sums);
    assert_eq!(read(&external), "outside sentinel\n");
    assert!(
        !fs::symlink_metadata(&output)
            .expect("output metadata")
            .file_type()
            .is_symlink()
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), b);
    assert!(f.git(&["status", "--porcelain"]).is_empty());

    // Same version and same tree, but another commit with a different message body.
    f.git(&[
        "commit",
        "--amend",
        "-qm",
        &format!("chore(release): v{NEW}"),
        "-m",
        "distinct commit",
    ]);
    let other = f.git(&["rev-parse", "HEAD"]);
    assert_ne!(other, b);
    assert_eq!(f.git(&["rev-parse", "HEAD^{tree}"]), tree);
    refused(
        "release-verify",
        "same tree and version under another commit",
        f.verify(&[]),
    );
    assert_eq!(read(&output), sums);
    f.manifest(&other, &"1".repeat(40));
    refused("release-verify", "wrong tree", f.verify(&[]));
    f.manifest(&other, &tree);
    let manifest = f.archives.join("manifest");
    let good = read(&manifest);
    for contents in [
        format!("{good}extra\n"),
        good.replacen(&sums[..64], &"A".repeat(64), 1),
        good.replacen(&sums[..64], &"0".repeat(64), 1),
    ] {
        put(&manifest, contents);
        refused(
            "release-verify",
            "malformed or mismatched digest",
            f.verify(&[]),
        );
        assert_eq!(read(&output), sums);
    }
    fs::remove_file(&manifest).expect("remove fixture manifest");
    refused("release-verify", "missing manifest", f.verify(&[]));
    put(&manifest, good);
    let additional = f.archives.join("ae-extra.tar.gz");
    fs::copy(f.archives.join(archive_name(DARWIN)), &additional).expect("extra archive");
    refused("release-verify", "extra bundle", f.verify(&[]));
    fs::remove_file(additional).expect("remove extra archive");
    let linux = f.archives.join(archive_name(LINUX));
    let relocated = f.home.join("outside-archive.tar.gz");
    fs::rename(&linux, &relocated).expect("relocate a valid archive");
    symlink(&relocated, &linux).expect("substitute an archive link");
    refused(
        "release-verify",
        "archive is a link to matching bytes",
        f.verify(&[]),
    );
    assert_eq!(read(&output), sums);
    fs::remove_file(linux).expect("remove one archive");
    refused("release-verify", "missing bundle", f.verify(&[]));
    assert_eq!(read(&output), sums);
    f.no_external_effect();
}

#[test]
fn release_verify_checks_archive_bytes_even_when_the_manifest_hashes_match() {
    let f = Fixture::new("relverify-archive");
    let b = f.make_b(&format!("chore(release): v{NEW}"));
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let output = f.archives.join("SHA256SUMS");
    put(&output, "existing output\n");
    f.archive(LINUX, Archive::Valid);
    let cases = [
        ("link", Archive::Link),
        ("special member", Archive::Special),
        ("extended header", Archive::Extended),
        ("owner", Archive::Owner),
        ("mode", Archive::Mode),
        ("duplicate member", Archive::Duplicate),
        ("missing member", Archive::OmitInstall),
        ("tar tail", Archive::TarTail),
        ("gzip tail", Archive::GzipTail),
        ("another installer", Archive::WrongInstall),
        ("wrong platform", Archive::WrongPlatform),
        ("wrong version in core", Archive::WrongVersion),
        ("home path", Archive::PrivatePath),
        ("root home path", Archive::RootHomePath),
    ];
    for (name, variant) in cases {
        f.archive(DARWIN, variant);
        f.manifest(&b, &tree);
        refused("release-verify", name, f.verify(&[]));
        assert_eq!(read(&output), "existing output\n", "{name}");
    }
    f.archive(DARWIN, Archive::Valid);
    let sums = f.manifest(&b, &tree);
    passed(f.verify(&[]));
    assert_eq!(read(&output), sums);
    let result = f.verify(&[("SPEC_MOVE_VERIFY", "yes")]);
    assert!(
        f.home.join("moved").exists(),
        "the data reader reached the fixture barrier"
    );
    refused(
        "release-verify",
        "HEAD moves during the verification",
        result,
    );
    assert_eq!(read(&output), sums);
    f.no_external_effect();
}

#[test]
fn release_prepare_refuses_when_the_callers_head_moves() {
    let f = Fixture::new("relprep-moved-head");
    refused(
        "release-prepare",
        "caller HEAD moved during the changelog step",
        f.prepare(&[("SPEC_MOVE_PREPARE", "yes")]),
    );
    assert_ne!(f.git(&["rev-parse", "HEAD"]), f.parent);
    f.no_candidate();
    f.one_worktree();
    f.no_external_effect();
}

fn assert_neutral_tar_headers(mut bytes: &[u8], tool: &str) {
    const BLOCK: usize = 512;
    let octal = |field: &[u8]| {
        let field = std::str::from_utf8(field).expect("ASCII tar number");
        usize::from_str_radix(field.trim_matches([' ', '\0']), 8).expect("octal tar number")
    };
    let mut members = Vec::new();
    while let Some((header, contents)) = bytes.split_first_chunk::<BLOCK>() {
        if header.iter().all(|&byte| byte == 0) {
            // The directory and its three files, nothing else: an upgrade refuses another member.
            members.sort();
            assert_eq!(
                members,
                ["", "SHA256SUMS", "ae-core", "install"],
                "{tool}: tar members"
            );
            return;
        }
        assert_eq!(octal(&header[108..116]), 0, "{tool}: uid");
        assert_eq!(octal(&header[116..124]), 0, "{tool}: gid");
        assert_eq!(&header[265..270], b"root\0", "{tool}: uname");
        assert_eq!(&header[297..302], b"root\0", "{tool}: gname");
        let size = octal(&header[124..136]);
        bytes = contents
            .get(size.next_multiple_of(BLOCK)..)
            .expect("complete tar member");
        let name = String::from_utf8_lossy(&header[..100]);
        let (_, inside) = name
            .trim_end_matches('\0')
            .split_once('/')
            .expect("a member below the root");
        members.push(inside.to_owned());
    }
    panic!("{tool}: missing tar end block");
}

#[test]
fn bundle_writes_neutral_owner_fields_on_the_available_tar_implementations() {
    let mut f = Fixture::new("relbundle-owner");
    let exe = f.home.join("fixture-program");
    executable(
        &exe,
        &format!("#!/bin/sh\n[ \"$1\" = --version ] || exit 91\nprintf '%s\\n' 'ae {NEW}'\n"),
    );
    let mut kinds = std::collections::BTreeSet::new();
    for tool in ["tar", "gtar", "bsdtar"] {
        let (rc, path, _) = run_in(
            &f.home,
            &f.repo,
            "sh",
            &["-c", "command -v \"$1\"", "sh", tool],
        );
        if rc != 0 {
            continue;
        }
        let version = passed(run_in(&f.home, &f.repo, path.trim(), &["--version"]));
        if !kinds.insert(version.lines().next().unwrap_or_default().to_owned()) {
            continue;
        }
        let bin = f.home.join(format!("tar-{tool}"));
        fs::create_dir(&bin).expect("tar override directory");
        symlink(path.trim(), bin.join("tar")).expect("tar fixture");
        let saved = f.path.clone();
        f.path = format!("{}:{saved}", bin.display());
        passed(f.just(
            &["bundle", NEW, DARWIN, exe.to_str().expect("program path")],
            &[],
        ));
        f.path = saved;
        fs::set_permissions(
            f.repo.join(format!("ae-{NEW}-{DARWIN}")),
            fs::Permissions::from_mode(0o755),
        )
        .expect("restore scratch directory permissions for cleanup");
        let archive = f.repo.join(archive_name(DARWIN));
        let tar = f.home.join("bundle.tar");
        passed(f.cmd(
            "sh",
            &[
                "-c",
                "gzip -dc \"$1\" >\"$2\"",
                "sh",
                archive.to_str().expect("archive path"),
                tar.to_str().expect("tar path"),
            ],
            &[],
        ));
        let bytes = fs::read(tar).expect("decompressed bundle");
        assert_neutral_tar_headers(&bytes, tool);
    }
    assert!(!kinds.is_empty(), "the bundle test needs system tar");
}

#[test]
fn bundles_passes_path_maps_to_the_compiler_and_refuses_a_blank_path() {
    let f = Fixture::new("relbundle-remap");
    fs::remove_file(f.repo.join(".local/build-host-refuse")).expect("enable fake compilation");
    let cargo_home = f.home.join("cargo-home");
    let rustup_home = f.home.join("rustup-home");
    let blank = f.home.join("with blank");
    let sysroot = f.home.join("sysroot");
    let llvm = sysroot.join("lib/rustlib/aarch64-apple-darwin/bin");
    for dir in [&cargo_home, &rustup_home, &blank, &llvm] {
        fs::create_dir_all(dir).expect("compiler fixture directory");
    }
    executable(&llvm.join("llvm-readobj"), "#!/bin/sh\nexit 90\n");
    executable(
        &f.bin.join("uname"),
        "#!/bin/sh\ncase \"$1\" in -m) echo arm64 ;; *) echo Darwin ;; esac\n",
    );
    executable(&f.bin.join(&f.musl_cc), "#!/bin/sh\nexit 90\n");
    executable(
        &f.bin.join("rustc"),
        "#!/bin/sh\ncase \"$*\" in '--print sysroot') echo \"$SPEC_SYSROOT\" ;; '-vV') echo 'host: aarch64-apple-darwin' ;; *) exit 90 ;; esac\n",
    );
    executable(
        &f.bin.join("cargo"),
        "#!/bin/sh\nprintf '%s\\n%s\\n' \"$RUSTFLAGS\" \"$CFLAGS\" >\"$SPEC_HOME/compiler-flags\"\nexit 94\n",
    );
    let flags_path = f.home.join("compiler-flags");
    let call = |cargo: &Path, encoded: Option<&str>| {
        let mut env = vec![
            ("SPEC_SYSROOT", sysroot.to_str().expect("sysroot")),
            ("CARGO_HOME", cargo.to_str().expect("cargo home")),
            ("RUSTUP_HOME", rustup_home.to_str().expect("rustup home")),
            ("RUSTFLAGS", "-Cdebuginfo=1"),
            ("CFLAGS", "-O1"),
        ];
        if let Some(value) = encoded {
            env.push(("CARGO_ENCODED_RUSTFLAGS", value));
        }
        f.just(&["bundles"], &env)
    };
    let (rc, out, err) = call(&cargo_home, None);
    assert_ne!(rc, 0, "fake cargo deliberately stops the build");
    assert!(flags_path.is_file(), "{out}{err}");
    let flags = read(&flags_path);
    let lines = flags.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    for (line, inherited, option) in [
        (lines[0], "-Cdebuginfo=1", "--remap-path-prefix="),
        (lines[1], "-O1", "-ffile-prefix-map="),
    ] {
        assert_eq!(line.split_whitespace().next(), Some(inherited), "{line}");
        for dir in [&cargo_home, &rustup_home, &f.repo] {
            let path = dir.canonicalize().expect("compiler fixture path");
            assert!(
                line.split_whitespace().any(|flag| flag
                    .strip_prefix(&format!("{option}{}=", path.display()))
                    .is_some_and(|target| target.starts_with('/')
                        && target != path.to_str().expect("compiler path"))),
                "missing a map for {}: {line}",
                path.display()
            );
        }
    }
    fs::remove_file(&flags_path).expect("clear compiler observation");
    let (rc, out, err) = call(&blank, None);
    assert_ne!(rc, 0, "{out}{err}");
    assert!(
        format!("{out}{err}").contains("blank") && !flags_path.exists(),
        "{out}{err}"
    );
    for encoded in ["", "-Cdebuginfo=2"] {
        let (rc, out, err) = call(&cargo_home, Some(encoded));
        assert_ne!(rc, 0, "{out}{err}");
        assert!(
            format!("{out}{err}").contains("CARGO_ENCODED_RUSTFLAGS") && !flags_path.exists(),
            "{out}{err}"
        );
    }
}

#[test]
fn release_prepare_preserves_every_historical_changelog_byte() {
    let f = Fixture::new("relprep-history");
    let generated = f.home.join("cliff-log");
    let previous = read(&f.repo.join("CHANGELOG.md"));
    // The generator can rewrite history even when every old heading is present.
    let old_output = read(&generated);
    assert!(old_output.contains("- Prior change."));
    put(
        &generated,
        old_output.replace("- Prior change.", "- Rewritten change."),
    );
    passed(f.prepare(&[]));
    let (header, earlier) = previous.split_once("\n\n").expect("changelog header");
    let expected = format!(
        "{header}\n\n{HEADING}\n{}\n- New change.\n\n{earlier}",
        f.proof_line()
    );
    let (status, raw, err) = f.cmd(
        "git",
        &["cat-file", "blob", &format!("{BRANCH}:CHANGELOG.md")],
        &[],
    );
    assert_eq!(status, 0, "{err}");
    assert_eq!(raw, expected);
    assert_eq!(read(&f.repo.join("CHANGELOG.md")), previous);
    f.one_worktree();
    f.no_external_effect();
}

#[test]
fn release_prepare_reports_tool_failures_and_removes_owned_scratch() {
    let f = Fixture::new("relprep-tool-errors");
    let git = f.bin.join("git");
    let original_git = read(&git);
    let matcher = r#"case "$1:$2:$SPEC_FAIL" in
    fetch:*:fetch|worktree:add:worktree|commit:*:commit)
        printf '%s\n' "$SPEC_FAIL" >>"$SPEC_HOME/failure-hit"
        exit 37 ;;
esac
"#;
    executable(
        &git,
        &original_git.replacen("#!/bin/sh\n", &format!("#!/bin/sh\n{matcher}"), 1),
    );
    let cliff = f.bin.join("git-cliff");
    let original_cliff = read(&cliff);
    let matcher = r#"if [ "$SPEC_FAIL" = generate ] && [ "$1" != --version ]; then
    printf '%s\n' "$SPEC_FAIL" >>"$SPEC_HOME/failure-hit"
    exit 37
fi
"#;
    executable(
        &cliff,
        &original_cliff.replacen("#!/bin/sh\n", &format!("#!/bin/sh\n{matcher}"), 1),
    );
    let hit = f.home.join("failure-hit");
    for failure in ["fetch", "worktree", "generate", "commit"] {
        f.forget_made();
        let response = f.prepare(&[("SPEC_FAIL", failure)]);
        assert_eq!(read(&hit), format!("{failure}\n"));
        fs::remove_file(&hit).expect("clear the tool observation");
        refused("release-prepare", failure, response);
        f.one_worktree();
        // Every file and folder that the recipe made through mktemp.
        f.made_is_gone(failure);
        // Anything else in the fixture's TMPDIR, whichever tool made it.
        assert_eq!(
            fs::read_dir(f.home.join("tmp"))
                .expect("scratch directory")
                .count(),
            0,
            "{failure} left files in TMPDIR"
        );
        assert_eq!(f.git(&["rev-parse", "HEAD"]), f.parent);
        f.no_candidate();
        f.no_external_effect();
    }
}

#[test]
fn release_verify_refuses_adjacent_version_digits_and_unrelated_tarballs() {
    let f = Fixture::new("relverify-exact-version");
    let b = f.make_b(&format!("chore(release): v{NEW}"));
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let output = f.archives.join("SHA256SUMS");
    f.archive(LINUX, Archive::Valid);
    f.archive(DARWIN, Archive::Valid);
    let sums = f.manifest(&b, &tree);
    passed(f.verify(&[]));
    for variant in [Archive::LeadingDigit, Archive::TrailingDigit] {
        f.archive(DARWIN, variant);
        f.manifest(&b, &tree);
        refused(
            "release-verify",
            "version with an adjacent digit",
            f.verify(&[]),
        );
        assert_eq!(read(&output), sums);
    }
    f.archive(DARWIN, Archive::Valid);
    f.manifest(&b, &tree);
    fs::copy(
        f.archives.join(archive_name(DARWIN)),
        f.archives.join("backup.tar.gz"),
    )
    .expect("extra archive");
    refused("release-verify", "unrelated tar.gz", f.verify(&[]));
    assert_eq!(read(&output), sums);
    f.no_external_effect();
}
