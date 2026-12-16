//! Exercise the real test and proof recipes with scripted results from nextest.
#![allow(
    clippy::expect_used,
    reason = "Scratch fixture failures name the failed test precondition."
)]

use std::{
    fmt::Write as _,
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use super::{read, root};
use crate::{
    cli::OwnedScratch,
    parity::{
        Invocation,
        capture::{ExitOutcome, raw},
    },
};

type Case<'a> = (&'a str, &'a str);
const UNIT: Case<'static> = ("ae", "gate::same");
const EARLY: Case<'static> = ("ae::it", "gate::alpha");
const SAME: Case<'static> = ("ae::it", "gate::same");
const PREFIX: Case<'static> = ("ae::it", "gate::same_extra");
const OUTSIDE: Case<'static> = ("ae::it", "outside::passes");
const WHOLE: &[Case<'static>] = &[UNIT, EARLY, SAME, PREFIX, OUTSIDE];
const MAC: &[Case<'static>] = &[UNIT, EARLY, SAME, PREFIX];
const ORDINARY: &str = r#"<failure type="test failure with exit code 101"/>"#;
const OLD: &str = "2026.1.1";
const NEW: &str = "2026.1.2";
const OLD_LOG: &str = "# Changelog\n\n## [v2026.1.1] - 2026-01-01\n\n- A prior change.\n";

fn junit(cases: &[Case<'_>], outcomes: &[(Case<'_>, &str)]) -> String {
    let count = |binary: Option<&str>, tag: &str| {
        cases
            .iter()
            .filter(|case| binary.is_none_or(|id| id == case.0))
            .filter(|&case| {
                outcomes
                    .iter()
                    .any(|(id, body)| id == case && body.starts_with(tag))
            })
            .count()
    };
    let (failures, errors) = (count(None, "<failure "), count(None, "<error "));
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"nextest-run\" tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" uuid=\"e59dabce-e821-4ffe-b3c7-8cb714923508\" timestamp=\"2026-01-02T12:00:00+00:00\" time=\"0.123\">\n",
        cases.len()
    );
    for binary in ["ae::it", "ae"] {
        let suite: Vec<_> = cases.iter().filter(|case| case.0 == binary).collect();
        if suite.is_empty() {
            continue;
        }
        let (failures, errors) = (
            count(Some(binary), "<failure "),
            count(Some(binary), "<error "),
        );
        writeln!(
            xml,
            "    <testsuite name=\"{binary}\" tests=\"{}\" disabled=\"0\" errors=\"{errors}\" failures=\"{failures}\">",
            suite.len()
        )
        .expect("format testsuite");
        for case in suite {
            let name = case.1;
            write!(
                xml,
                "        <testcase name=\"{name}\" classname=\"{binary}\" timestamp=\"2026-01-02T12:00:00+00:00\" time=\"0.001\""
            )
            .expect("format testcase");
            if let Some((_, body)) = outcomes.iter().find(|(id, _)| id == case) {
                writeln!(xml, ">{body}</testcase>").expect("format testcase outcome");
            } else {
                xml.push_str(">\n        </testcase>\n");
            }
        }
        xml.push_str("    </testsuite>\n");
    }
    xml.push_str("</testsuites>\n");
    xml
}

fn write_file(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().expect("file has a parent")).expect("fixture directory");
    fs::write(path, bytes).unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
}

fn executable(path: &Path, bytes: &str) {
    write_file(path, bytes);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("fixture executable");
}

fn passed((code, out, err): (i32, String, String)) -> String {
    assert_eq!(code, 0, "{out}{err}");
    out
}

struct Fixture {
    scratch: OwnedScratch,
    repo: PathBuf,
    path: String,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let scratch = OwnedScratch::root("rr", name);
        let repo = scratch.join("repo");
        let bin = scratch.join("bin");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").expect("test PATH")
        );
        let f = Self {
            scratch,
            repo,
            path,
        };
        let justfile = read(&root().join("justfile"));
        write_file(&f.repo.join("justfile"), &justfile);
        f.seed_checkout();
        f.tools(&justfile);
        f.git(&["init", "-qb", "main"]);
        f.git(&["config", "user.name", "Release Fixture"]);
        f.git(&["config", "user.email", "release@example.invalid"]);
        f.commit("seed");
        f
    }

    fn seed_checkout(&self) {
        for (file, body) in [
            (".gitignore", "/.local/\n/target/\n/dist/\n"),
            (".config/macos-subset", "unit\nmodule gate\n"),
            ("rust-toolchain.toml", "[toolchain]\nchannel = \"1.97.1\"\n"),
            ("install", "#!/bin/sh\nexit 0\n"),
            ("CHANGELOG.md", OLD_LOG),
        ] {
            write_file(&self.repo.join(file), body);
        }
        write_file(
            &self.repo.join(".config/nextest.toml"),
            read(&root().join(".config/nextest.toml")),
        );
        self.version(OLD);
        self.executable_files();
    }

    fn version(&self, version: &str) {
        let lock = format!("version = 4\n\n[[package]]\nname = \"ae\"\nversion = \"{version}\"\n");
        let badge = format!(
            "[![Release: {version}](https://img.shields.io/badge/release-{version}-blue.svg)](https://github.com/clemens33/ae/releases)\n"
        );
        write_file(
            &self.repo.join("Cargo.toml"),
            format!("[package]\nname = \"ae\"\nversion = \"{version}\"\n"),
        );
        for name in ["Cargo.lock", "fuzz/Cargo.lock"] {
            write_file(&self.repo.join(name), &lock);
        }
        for name in ["README.md", "docs/index.md"] {
            write_file(&self.repo.join(name), &badge);
        }
    }

    fn executable_files(&self) {
        for name in ["debug/ae", "debug/deps/ae-00001", "debug/deps/it-00002"] {
            executable(&self.repo.join("target").join(name), "#!/bin/sh\nexit 0\n");
        }
    }

    fn tools(&self, justfile: &str) {
        let bin = self.scratch.join("bin");
        executable(&bin.join("cargo"), CARGO);
        executable(&bin.join("inventory"), INVENTORY);
        executable(&bin.join("ssh"), SSH);
        executable(&bin.join("uname"), UNAME);
        executable(&bin.join("tmux"), TMUX);
        executable(&bin.join("date"), DATE);
        executable(&bin.join("git-cliff"), CLIFF);
        executable(
            &bin.join("rustc"),
            "#!/bin/sh\necho 'rustc 1.97.1 (fixture)'\n",
        );
        executable(&bin.join("hostname"), "#!/bin/sh\necho \"$SPEC_HOST\"\n");
        for name in [
            "claude", "codex", "gemini", "agy", "grok", "muse", "opencode", "taplo",
        ] {
            executable(&bin.join(name), "#!/bin/sh\necho 'fixture 1.0'\n");
        }
        for (name, pin) in [
            ("nextest", "NEXTEST_VERSION"),
            ("cliff", "GIT_CLIFF_VERSION"),
        ] {
            let prefix = format!("{pin} := \"");
            let value = justfile
                .lines()
                .find_map(|line| line.strip_prefix(&prefix)?.strip_suffix('"'))
                .expect("fixture tool pin");
            write_file(&self.scratch.join(name), value);
        }
    }

    fn run(&self, program: &str, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
        let mut invocation = Invocation::new(program)
            .env_cleared()
            .env("PATH", &self.path)
            .env("HOME", &*self.scratch)
            .env("TMPDIR", &*self.scratch)
            .env("AE_TEST_TMPDIR", &*self.scratch)
            .env("SHELL", "/bin/sh")
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_GLOBAL", self.scratch.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("AE_LANE_MIN_FREE_GIB", "0")
            .env("AE_LANE_MAX_TEMP_C", "0")
            .env("CARGO_BUILD_JOBS", "2")
            .env("NEXTEST_TEST_THREADS", "2")
            .env("SPEC", &*self.scratch)
            .env("SPEC_HOST", "local-fixture")
            .env("SPEC_OS", "")
            .env("SPEC_TREE", &self.repo);
        for arg in args {
            invocation = invocation.arg(arg);
        }
        for (key, value) in extra {
            invocation = invocation.env(key, value);
        }
        let (out, err) = (self.scratch.join("stdout"), self.scratch.join("stderr"));
        let status =
            raw::run(&invocation, &self.repo, &out, &err).expect("run recipe or fixture tool");
        let code = match status.outcome() {
            ExitOutcome::Code(code) => code,
            ExitOutcome::Signalled => -1,
        };
        (code, read(&out), read(&err))
    }

    fn git(&self, args: &[&str]) -> String {
        passed(self.run("git", args, &[])).trim().to_owned()
    }

    fn commit(&self, subject: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", subject]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn tree(&self) -> String {
        self.git(&["rev-parse", "HEAD^{tree}"])
    }

    fn lane(&self, mac: bool) -> (i32, String, String) {
        if mac {
            self.run("just", &["test-macos"], &[("SPEC_OS", "Darwin")])
        } else {
            self.run("just", &["test"], &[])
        }
    }

    fn step(&self, n: usize, code: i32, xml: Option<&str>, action: &str) {
        let dir = self.scratch.join(format!("steps/{n}"));
        write_file(&dir.join("code"), code.to_string());
        if let Some(xml) = xml {
            write_file(&dir.join("xml"), xml);
        }
        write_file(&dir.join("action"), action);
    }

    fn passes(&self, first: usize, cases: &[Case<'_>]) {
        for (offset, &case) in cases.iter().enumerate() {
            self.step(first + offset, 0, Some(&junit(&[case], &[])), "");
        }
    }

    fn trace(&self) -> String {
        fs::read_to_string(self.scratch.join("trace")).unwrap_or_default()
    }

    fn reset_trace(&self) {
        for name in ["trace", "calls"] {
            write_file(&self.scratch.join(name), "");
        }
    }

    fn run_count(&self) -> usize {
        self.trace()
            .lines()
            .filter(|line| line.starts_with("run\t"))
            .count()
    }

    fn junit_path(&self) -> PathBuf {
        self.repo.join("target/nextest/default/junit.xml")
    }

    fn receipt_path(&self, mac: bool) -> PathBuf {
        let prefix = if mac { "macos-" } else { "" };
        self.repo
            .join(format!(".local/gate-receipts/{prefix}{}", self.tree()))
    }
}

const CARGO: &str = r#"#!/bin/sh
set -eu
case "$1" in
    +*) shift ;;
esac
case "$1:$2" in
    fmt:*|clippy:*|check:*)
        printf '%s\n' "$1" >>"$SPEC/trace"
        exit 0 ;;
    run:*) cat >/dev/null; exec cat "$SPEC/selector-answer" ;;
    test:--doc)
        printf '%s\n' doctests >>"$SPEC/trace"
        if [ -f "$SPEC/on-doctests" ]; then . "$SPEC/on-doctests"; fi
        exit 0 ;;
    nextest:--version) printf 'cargo-nextest %s\n' "$(cat "$SPEC/nextest")"; exit 0 ;;
    nextest:list|nextest:run) ;;
    *) printf 'unexpected cargo invocation: %s\n' "$*" >&2; exit 97 ;;
esac
sub=$2
shift 2
filter= format= list_type= target="${CARGO_TARGET_DIR:-$SPEC_TREE/target}"
threads="${NEXTEST_TEST_THREADS:-}" profile="${NEXTEST_PROFILE:-default}" config=
locked=no features=no
while [ "$#" -gt 0 ]; do
    case "$1" in
        -E|--filterset) filter="${filter:+$filter | }$2"; shift ;;
        --filterset=*) filter="${filter:+$filter | }${1#*=}" ;;
        --test-threads) threads=$2; shift ;;
        --test-threads=*) threads=${1#*=} ;;
        -P|--profile) profile=$2; shift ;;
        --profile=*) profile=${1#*=} ;;
        --target-dir) target=$2; shift ;;
        --target-dir=*) target=${1#*=} ;;
        --list-type) list_type=$2; shift ;;
        --list-type=*) list_type=${1#*=} ;;
        --message-format) format=$2; shift ;;
        --message-format=*) format=${1#*=} ;;
        --config-file) config=$2; shift ;;
        --config-file=*) config=${1#*=} ;;
        --locked) locked=yes ;;
        --all-features) features=yes ;;
    esac
    shift
done
if [ "$sub" = list ]; then
    printf 'list\t%s\n' "$filter" >>"$SPEC/trace"
    case "$format:$list_type" in
        json*:*) exec "$SPEC/bin/inventory" "$filter" "$list_type" "$target" ;;
    esac
    printf '%s\n' 'ae gate::same' "ae::it ${SPEC_ALPHA_CASE:-gate::alpha}" 'ae::it gate::same' 'ae::it gate::same_extra'
    case "$filter" in *'test(/^(gate)::/)'*) ;; *) printf '%s\n' 'ae::it outside::passes' ;; esac
    exit 0
fi
printf 'run\t%s\t%s\t%s\t%s\n' "$filter" "$threads" "$locked" "$features" >>"$SPEC/trace"
n=$(cat "$SPEC/calls" 2>/dev/null || true)
n=${n:-0}
n=$((n + 1))
printf '%s\n' "$n" >"$SPEC/calls"
step="$SPEC/steps/$n"
[ -f "$step/code" ] || { echo "unexpected nextest run $n" >&2; exit 96; }
report="${NEXTEST_JUNIT:-target/nextest/$profile/junit.xml}"
# A different profile or explicit JUnit configuration can give a repeat its own report.
if [ -n "$config" ]; then
    selected=$(awk -v header="[profile.$profile.junit]" '
        /^\[/ { active = ($0 == header) }
        active && /^path *=/ { split($0, p, "\""); print p[2]; exit }
    ' "$config")
    case "$selected" in
        /*) report=$selected ;;
        ?*) report="target/nextest/$profile/$selected" ;;
    esac
fi
if [ "$n" -gt 1 ] && { [ -e "$report" ] || [ -L "$report" ]; }; then
    printf '%s\n' stale-repeat-report >>"$SPEC/trace"
fi
mkdir -p "$(dirname "$report")"
action=$(cat "$step/action")
case "$action" in
    link) ln -s "$step/xml" "$report" ;;
    dirty) echo dirty >>"$SPEC_TREE/README.md" ;;
    move) git -C "$SPEC_TREE" commit --allow-empty -qm 'advance during repeat' ;;
    replace-unit) printf '%s\n' changed >>"$target/debug/deps/ae-00001" ;;
    replace-product) printf '%s\n' changed >>"$target/debug/ae" ;;
    term) kill -TERM "$$" ;;
esac
if [ -f "$step/xml" ] && [ ! -L "$report" ]; then
    cp "$step/xml" "$report"
fi
code=$(cat "$step/code")
case "$action" in
    leak|leak-side)
        case "$action" in
            leak) echo 'LEAK [fixture] ae::it gate::alpha' >&2 ;;
            leak-side) echo 'LEAK [fixture] ae::it gate::same_extra' >&2 ;;
        esac
        if awk -v selected="[profile.$profile]" '
            $0 == selected { scope = "selected"; next }
            $0 == "[profile.default]" { scope = "default"; next }
            /^\[/ { scope = "" }
            /^[[:space:]]*leak-timeout[[:space:]]*=/ && scope != "" {
                result[scope] = /result[[:space:]]*=[[:space:]]*"fail"/
            }
            END { exit !("selected" in result ? result["selected"] : result["default"]) }
        ' "${config:-.config/nextest.toml}"; then
            code=100
        fi ;;
    flake)
        # A native retry can hide the intended first failure before the recipe sees exit 100.
        case "${NEXTEST_RETRIES:-0}" in 0) ;; *) code=0 ;; esac ;;
esac
if [ -f "$step/after-report" ]; then . "$step/after-report"; fi
exit "$code"
"#;

const UNAME: &str = r#"#!/bin/sh
case "$1:${SPEC_OS:-}" in
    -s:Darwin) echo Darwin ;;
    -m:Darwin) echo arm64 ;;
    *) exec /usr/bin/uname "$@" ;;
esac
"#;

const TMUX: &str = r#"#!/bin/sh
case "$*" in
    -V) echo 'tmux 3.5' ;;
    *list-sessions*) exit 1 ;;
esac
"#;

const DATE: &str = r#"#!/bin/sh
case "$*" in
    '-u +%s') echo 1767355200 ;;
    '-u +%Y') echo 2026 ;;
    '-u +%m') echo 01 ;;
    '-u +%Y-%m-%dT%H:%M:%SZ') echo 2026-01-02T12:00:00Z ;;
    *) exec /bin/date "$@" ;;
esac
"#;

const SSH: &str = r#"#!/bin/sh
while [ "$#" -gt 0 ] && [ "$1" != -- ]; do shift; done
[ "$#" -gt 2 ] && [ "$2" = proof@example.invalid ] || exit 98
shift 2
export SPEC_HOST=whole-fixture
if [ "$#" -eq 1 ]; then exec /bin/sh -c "$1"; fi
exec "$@"
"#;

const CLIFF: &str = r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then
    printf 'git-cliff %s\n' "$(cat "$SPEC/cliff")"
    exit 0
fi
tag=
out=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --tag) tag=$2; shift ;;
        -o) out=$2; shift ;;
    esac
    shift
done
[ "$tag" = v2026.1.2 ]
if [ -n "$out" ]; then
    printf '# Changelog\n\n## [%s] - 2026-01-02\n\n- A new change.\n\n' "$tag" >"$out"
    sed -n '/^## /,$p' "$SPEC_TREE/CHANGELOG.md" >>"$out"
else
    printf '%s\n' '- A new change.'
fi
"#;

fn accepted_repeat(f: &Fixture, mac: bool, failures: &[Case<'_>]) -> String {
    let selection = if mac { MAC } else { WHOLE };
    let failed: Vec<_> = failures.iter().map(|&case| (case, ORDINARY)).collect();
    let first = junit(selection, &failed);
    f.step(1, 100, Some(&first), "");
    for (index, &case) in failures.iter().enumerate() {
        f.passes(2 + index * 3, &[case; 3]);
    }
    let (status, out, err) = f.lane(mac);
    assert_eq!(status, 0, "{out}{err}");
    let log = format!("{out}{err}");
    assert_eq!(read(&f.junit_path()), first, "first report remains intact");

    let trace = f.trace();
    assert!(!trace.contains("stale-repeat-report"), "{trace}");
    let runs: Vec<_> = trace
        .lines()
        .filter(|line| line.starts_with("run\t"))
        .collect();
    assert_eq!(runs.len(), 1 + failures.len() * 3, "{trace}");
    for (calls, &(binary, name)) in runs[1..].chunks_exact(3).zip(failures) {
        let expected = format!("run\tbinary_id(={binary}) & test(={name})\t1\tyes\tyes");
        assert_eq!(calls, &[expected.as_str(); 3], "{trace}");
        for pass in 1..=3 {
            assert!(
                log.contains(&format!("repeat: {binary} {name}: pass {pass} of 3")),
                "{log}"
            );
        }
    }
    let summary = format!(
        "repeat: {} of {} tests failed once and passed 3 of 3 repeats: ",
        failures.len(),
        selection.len(),
    );
    let mut names = log
        .lines()
        .find_map(|line| line.strip_prefix(&summary))
        .unwrap_or_else(|| panic!("missing repeat summary: {log}"));
    for &(binary, name) in failures {
        names = names
            .split_once(&format!("{binary} {name}"))
            .unwrap_or_else(|| panic!("missing or out-of-order repeat name: {log}"))
            .1;
    }
    if mac {
        assert!(!trace.lines().any(|line| line == "doctests"), "{trace}");
        let initial_filter = runs[0].split('\t').nth(1).expect("subset filter");
        assert!(!initial_filter.is_empty(), "{trace}");
        assert!(
            trace
                .lines()
                .any(|line| line.strip_prefix("list\t") == Some(initial_filter)),
            "{trace}"
        );
    } else {
        assert_eq!(
            trace.lines().rfind(|line| !line.starts_with("list\t")),
            Some("doctests"),
            "{trace}"
        );
    }
    read(&f.receipt_path(mac))
}

fn without_time(input: &str) -> String {
    input
        .lines()
        .filter(|line| !line.starts_with("time="))
        .collect::<Vec<_>>()
        .join("\n")
}

fn with_repeats(receipt: &str, count: usize, names: &str) -> String {
    format!(
        "{}repeated={count}\nrepeated_tests={names}\n",
        receipt.replacen("version=1\n", "version=2\n", 1)
    )
}

#[test]
fn three_failures_are_repeated_in_binary_and_test_order_before_doctests() {
    let f = Fixture::new("order");
    let v2 = accepted_repeat(&f, false, &[UNIT, EARLY, SAME]);
    f.reset_trace();
    f.step(1, 0, Some(&junit(WHOLE, &[])), "");
    let (code, out, err) = f.lane(false);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!format!("{out}{err}").contains("repeat:"), "{out}{err}");
    assert_eq!(f.run_count(), 1);
    let v1 = read(&f.receipt_path(false));
    assert!(v1.starts_with("version=1\n"), "{v1}");
    assert!(!v1.contains("repeated"), "{v1}");
    assert_eq!(
        without_time(&v2),
        without_time(&with_repeats(
            &v1,
            3,
            "ae gate::same;ae::it gate::alpha;ae::it gate::same"
        ))
    );
}

#[test]
fn macos_uses_its_own_selection_and_only_repeats_the_single_failure() {
    let f = Fixture::new("mac");
    let v2 = accepted_repeat(&f, true, &[SAME]);
    assert!(
        !f.receipt_path(false).exists(),
        "no whole receipt from the subset"
    );
    f.reset_trace();
    f.step(1, 0, Some(&junit(MAC, &[])), "");
    let (code, out, err) = f.lane(true);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!format!("{out}{err}").contains("repeat:"), "{out}{err}");
    assert_eq!(f.run_count(), 1);
    let v1 = read(&f.receipt_path(true));
    assert!(v1.starts_with("kind=macos-subset\nversion=1\n"), "{v1}");
    assert!(!v1.contains("repeated"), "{v1}");
    assert_eq!(
        without_time(&v2),
        without_time(&with_repeats(&v1, 1, "ae::it gate::same"))
    );
}

#[test]
fn a_clean_green_whole_run_keeps_its_calls_and_version_one_receipt() {
    let f = Fixture::new("green");
    let initial = junit(WHOLE, &[]);
    f.step(1, 0, Some(&initial), "");
    let (code, out, err) = f.lane(false);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!format!("{out}{err}").contains("repeat:"), "{out}{err}");
    let trace = f.trace();
    let calls: Vec<_> = trace
        .lines()
        .map(|line| line.split('\t').next().unwrap_or(""))
        .collect();
    assert_eq!(
        calls,
        ["fmt", "fmt", "clippy", "check", "run", "doctests", "list"],
        "{trace}"
    );
    assert_eq!(read(&f.junit_path()), initial);
    let receipt = read(&f.receipt_path(false));
    assert!(receipt.starts_with("version=1\n"), "{receipt}");
    assert!(receipt.contains("\ninventory_count=5\n"), "{receipt}");
    assert_eq!(receipt.lines().count(), 14, "{receipt}");
}

#[test]
fn a_filtered_lane_returns_the_original_failure_without_a_repeat_or_receipt() {
    let f = Fixture::new("filter");
    f.step(1, 100, Some(&junit(WHOLE, &[(EARLY, ORDINARY)])), "");
    let (code, out, err) = f.run(
        "just",
        &["_tmux-isolated", "test", "-E", "test(=gate::alpha)"],
        &[],
    );
    assert_eq!(code, 100, "{out}{err}");
    assert!(!format!("{out}{err}").contains("repeat:"), "{out}{err}");
    assert_eq!(f.run_count(), 1);
    assert!(!f.trace().lines().any(|line| line == "doctests"));
    assert!(!f.receipt_path(false).exists());
}

#[test]
fn an_inherited_label_cannot_enable_repeats_in_pre() {
    let f = Fixture::new("pre-label");
    f.step(1, 100, Some(&junit(WHOLE, &[(EARLY, ORDINARY)])), "");
    f.passes(2, &[EARLY; 3]);
    let (code, out, err) = f.run("just", &["pre"], &[("AE_TEST_REPEATS", "subset")]);
    assert_eq!(code, 100, "{out}{err}");
    assert!(!err.contains("repeat:"), "{out}{err}");
    assert_eq!(f.run_count(), 1);
    assert!(!f.trace().lines().any(|line| line.starts_with("list\t")));
    assert!(!f.receipt_path(false).exists());
}

#[test]
fn test_affected_does_not_repeat_even_when_the_selector_chooses_the_whole_suite() {
    let f = Fixture::new("aff-whole");
    let base = f.git(&["rev-parse", "HEAD"]);
    let lock = f.repo.join("Cargo.lock");
    write_file(&lock, format!("{}\n# Changed build input\n", read(&lock)));
    f.commit("change a build input");
    write_file(
        &f.scratch.join("selector-answer"),
        "version 1\nverdict whole\nreason build-input Cargo.lock\ndoctests yes\ncheck no\nend\n",
    );
    f.step(1, 100, Some(&junit(WHOLE, &[(EARLY, ORDINARY)])), "");
    f.passes(2, &[EARLY; 3]);

    let (code, out, err) = f.run("just", &["test-affected", &format!("base={base}")], &[]);
    assert_eq!(code, 100, "{out}{err}");
    assert!(
        err.contains("test-affected: whole: build-input: Cargo.lock"),
        "the whole verdict must come from the selector: {out}{err}"
    );
    assert!(!format!("{out}{err}").contains("repeat:"), "{out}{err}");
    let trace = f.trace();
    assert_eq!(f.run_count(), 1, "{trace}");
    assert!(trace.lines().any(|line| line.starts_with("run\t\t")));
    assert!(!trace.lines().any(|line| line == "doctests"), "{trace}");
    assert!(!f.receipt_path(false).exists());
    assert!(
        !f.repo
            .join(format!(".local/gate-receipts/merge-{}", f.tree()))
            .exists()
    );
}

#[test]
fn only_fresh_complete_reports_of_ordinary_failures_are_eligible() {
    let valid = junit(WHOLE, &[(EARLY, ORDINARY)]);
    let four = junit(
        WHOLE,
        &[
            (UNIT, ORDINARY),
            (EARLY, ORDINARY),
            (SAME, ORDINARY),
            (PREFIX, ORDINARY),
        ],
    );
    let duplicate = junit(&[UNIT, EARLY, SAME, SAME, OUTSIDE], &[(EARLY, ORDINARY)]);
    let foreign = valid.replace("outside::passes", "outside::foreign");
    let missing_test = junit(&WHOLE[..4], &[(EARLY, ORDINARY)]);
    let inconsistent = valid.replacen("tests=\"5\"", "tests=\"6\"", 1);
    let truncated = valid.trim_end_matches("</testsuites>\n").to_owned();
    let nonordinary: Vec<_> = [
        r#"<failure type="test timeout"/>"#,
        r#"<failure type="test abort"/>"#,
        r#"<failure type="test failure with exit code 101 (leaked handles)"/>"#,
        r#"<error type="execution failure"/>"#,
        r#"<failure type="test failure with exit code 1"/>"#,
        r#"<failure type="unknown"/>"#,
    ]
    .into_iter()
    .map(|body| junit(WHOLE, &[(EARLY, body)]))
    .collect();
    let not_plain: Vec<_> = [
        "<skipped/>",
        r#"<flakyFailure type="test failure with exit code 101"/>"#,
        r#"<rerunFailure type="test failure with exit code 101"/>"#,
        r#"<error type="test passed but leaked handles"/>"#,
        "<unknown/>",
    ]
    .into_iter()
    .map(|body| junit(WHOLE, &[(EARLY, ORDINARY), (SAME, body)]))
    .collect();

    let mut cases = vec![
        ("four", 100, Some(four.as_str()), ""),
        ("duplicate", 100, Some(duplicate.as_str()), ""),
        ("foreign", 100, Some(foreign.as_str()), ""),
        ("missing-case", 100, Some(missing_test.as_str()), ""),
        ("inconsistent-total", 100, Some(inconsistent.as_str()), ""),
        ("truncated", 100, Some(truncated.as_str()), ""),
        ("missing-report", 100, None, ""),
        ("old-report", 100, None, "old"),
        ("symbolic-link", 100, Some(valid.as_str()), "link"),
        ("other-status", 101, Some(valid.as_str()), ""),
        ("other-status-above-128", 200, Some(valid.as_str()), ""),
        ("interrupted", 143, Some(valid.as_str()), ""),
    ];
    cases.extend(
        nonordinary
            .iter()
            .map(|xml| ("nonordinary", 100, Some(xml.as_str()), "")),
    );
    cases.extend(
        not_plain
            .iter()
            .map(|xml| ("nonplain-pass", 100, Some(xml.as_str()), "")),
    );
    for (index, (case, status, xml, action)) in cases.into_iter().enumerate() {
        let f = Fixture::new(&format!("a{index}"));
        if action == "old" {
            write_file(&f.junit_path(), &valid);
        }
        f.step(1, status, xml, action);
        let (code, out, err) = f.lane(false);
        assert_eq!(code, status, "{case}: {out}{err}");
        assert_eq!(f.run_count(), 1, "{case}: {out}{err}");
        assert!(!f.trace().lines().any(|line| line == "doctests"), "{case}");
        assert!(!f.receipt_path(false).exists(), "{case}");
        assert_eq!(
            err.lines()
                .filter(|line| line
                    .strip_prefix("repeat: refused: ")
                    .is_some_and(|why| !why.trim().is_empty()))
                .count(),
            1,
            "{case}: {out}{err}"
        );
    }
}

#[test]
fn malformed_xml_and_nonpassing_metadata_cannot_qualify_for_repeats() {
    let valid = junit(WHOLE, &[(EARLY, ORDINARY)]);
    let timeout = valid.replace(
        "name=\"gate::same_extra\"",
        "name=\"gate::same_extra\" status=\"timeout\"",
    );
    let skipped = valid.replacen("disabled=\"0\"", "skipped=\"1\"", 1);
    let malformed = ["raw & byte", "&#0;", "&#xD800;", "&#x110000;", "\u{fffe}"]
        .into_iter()
        .map(|body| {
            let output = format!("<system-out>{body}</system-out>");
            junit(WHOLE, &[(EARLY, ORDINARY), (SAME, &output)])
        });
    for (index, xml) in [timeout, skipped].into_iter().chain(malformed).enumerate() {
        let f = Fixture::new(&format!("bad-xml{index}"));
        f.step(1, 100, Some(&xml), "");
        f.passes(2, &[EARLY; 3]);
        let (code, out, err) = f.lane(false);
        assert_eq!(code, 100, "case {index}: {out}{err}");
        assert_eq!(f.run_count(), 1, "case {index}: {out}{err}");
        assert!(err.contains("repeat: refused:"), "case {index}: {out}{err}");
        assert!(!f.receipt_path(false).exists());
        assert_eq!(read(&f.junit_path()), xml);
    }
}

#[test]
fn repeat_eligibility_limits_the_full_binary_and_test_name_to_256_bytes() {
    for len in [256, 257] {
        let f = Fixture::new(&format!("name{len}"));
        let name = format!("gate::{}", "a".repeat(len - "ae::it gate::".len()));
        let case = ("ae::it", name.as_str());
        let selection = [UNIT, case, SAME, PREFIX, OUTSIDE];
        let initial = junit(&selection, &[(case, ORDINARY)]);
        f.step(1, 100, Some(&initial), "");
        f.passes(2, &[case; 3]);

        let (code, out, err) = f.run("just", &["test"], &[("SPEC_ALPHA_CASE", &name)]);
        assert_eq!(read(&f.junit_path()), initial);
        if len == 256 {
            assert_eq!(code, 0, "{out}{err}");
            assert_eq!(f.run_count(), 4);
            assert!(
                read(&f.receipt_path(false))
                    .ends_with(&format!("repeated=1\nrepeated_tests=ae::it {name}\n"))
            );
        } else {
            assert_eq!(code, 100, "{out}{err}");
            assert_eq!(f.run_count(), 1);
            assert!(!f.receipt_path(false).exists());
            assert!(
                err.lines()
                    .any(|line| line.starts_with("repeat: refused: ")),
                "{out}{err}"
            );
        }
    }
}

#[test]
fn a_large_failure_report_with_native_binary_metadata_can_recover() {
    let f = Fixture::new("large-report");
    let output = "escaped &lt; &amp; &#x9; and π\n".repeat(3_000);
    assert!(output.len() > 65_536);
    let failure = format!("{ORDINARY}<system-out>{output}</system-out>");
    let first = junit(WHOLE, &[(EARLY, &failure)]);
    f.step(1, 100, Some(&first), "");
    f.passes(2, &[EARLY; 3]);

    let (code, out, err) = f.lane(false);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(f.run_count(), 4);
    assert_eq!(read(&f.junit_path()), first);
    assert!(
        read(&f.receipt_path(false)).ends_with("repeated=1\nrepeated_tests=ae::it gate::alpha\n")
    );
}

#[test]
fn the_binary_list_must_cover_every_selected_binary() {
    let f = Fixture::new("missing-binary");
    let first = junit(WHOLE, &[(UNIT, ORDINARY)]);
    f.step(1, 100, Some(&first), "");
    f.passes(2, &[UNIT; 3]);

    // The failed test binary is present. The missing binary ran only passing tests.
    let (code, out, err) = f.run("just", &["test"], &[("SPEC_OMIT_IT_BINARY", "1")]);
    assert_eq!(code, 100, "{out}{err}");
    assert_eq!(f.run_count(), 1, "{out}{err}");
    assert!(err.contains("repeat: refused:"), "{out}{err}");
    assert!(!f.receipt_path(false).exists());
    assert_eq!(read(&f.junit_path()), first);
}

#[test]
fn a_public_report_from_another_run_cannot_make_a_failure_eligible() {
    let f = Fixture::new("foreign-report");
    let first = junit(
        WHOLE,
        &[
            (UNIT, ORDINARY),
            (EARLY, ORDINARY),
            (SAME, ORDINARY),
            (PREFIX, ORDINARY),
        ],
    );
    let foreign = junit(WHOLE, &[(EARLY, ORDINARY)]);
    f.step(1, 100, Some(&first), "");
    f.passes(2, &[EARLY; 3]);
    write_file(&f.scratch.join("foreign.xml"), foreign);
    write_file(
        &f.scratch.join("steps/1/after-report"),
        r#"dir="$SPEC_TREE/target/nextest/default"
mkdir -p "$dir"
cp "$SPEC/foreign.xml" "$dir/junit.xml"
"#,
    );

    let (code, out, err) = f.lane(false);
    assert_eq!(code, 100, "{out}{err}");
    assert_eq!(f.run_count(), 1, "{out}{err}");
    assert!(err.contains("repeat: refused:"), "{out}{err}");
    assert_eq!(read(&f.junit_path()), first);
    assert!(!f.receipt_path(false).exists());
}

#[test]
fn a_second_run_during_doctests_cannot_change_the_first_runs_receipt_or_report() {
    for (name, nested, env) in [
        ("nested-subset", "SPEC_OS=Darwin just test-macos", &[][..]),
        (
            "nested-whole",
            "AE_REPEAT_RUN=shared-fixture just test",
            &[("AE_REPEAT_RUN", "shared-fixture")][..],
        ),
    ] {
        let f = Fixture::new(name);
        let first = junit(WHOLE, &[(EARLY, ORDINARY)]);
        let nested_cases = if env.is_empty() { MAC } else { WHOLE };
        f.step(1, 100, Some(&first), "");
        f.passes(2, &[EARLY; 3]);
        f.step(5, 0, Some(&junit(nested_cases, &[])), "");
        write_file(
            &f.scratch.join("on-doctests"),
            format!(
                "if [ ! -e \"$SPEC/nested\" ]; then\n    : >\"$SPEC/nested\"\n    {nested}\nfi\n"
            ),
        );

        let (code, out, err) = f.run("just", &["test"], env);
        if !env.is_empty() && code != 0 {
            // Refusing a caller-supplied run identity before testing also protects the receipt.
            assert_eq!(f.run_count(), 0, "{out}{err}");
            assert!(!f.receipt_path(false).exists());
            continue;
        }
        assert_eq!(code, 0, "{name}: {out}{err}");
        assert_eq!(f.run_count(), 5, "{name}: {out}{err}");
        assert_eq!(read(&f.junit_path()), first, "{name}");
        let receipt = read(&f.receipt_path(false));
        assert!(
            receipt.ends_with("repeated=1\nrepeated_tests=ae::it gate::alpha\n"),
            "{name}: {receipt}"
        );
        if env.is_empty() {
            assert!(read(&f.receipt_path(true)).contains("\nversion=1\n"));
        }
    }
}

#[test]
fn a_foreign_report_during_cleanup_does_not_replace_the_first_report() {
    let f = Fixture::new("cleanup-report");
    let first = junit(WHOLE, &[(EARLY, ORDINARY)]);
    f.step(1, 100, Some(&first), "");
    f.passes(2, &[EARLY; 3]);
    write_file(&f.scratch.join("foreign.xml"), junit(WHOLE, &[]));
    executable(
        &f.scratch.join("bin/tmux"),
        &TMUX.replace(
            "*list-sessions*) exit 1 ;;",
            r#"*list-sessions*)
        dir="$SPEC_TREE/target/nextest/default"
        mkdir -p "$dir" && cp "$SPEC/foreign.xml" "$dir/junit.xml" && : >"$SPEC/cleanup-wrote"
        exit 1 ;;"#,
        ),
    );

    let (code, out, err) = f.lane(false);
    assert_eq!(code, 0, "{out}{err}");
    assert!(f.scratch.join("cleanup-wrote").exists(), "{out}{err}");
    assert_eq!(f.run_count(), 4, "{out}{err}");
    assert_eq!(read(&f.junit_path()), first);
    assert!(read(&f.receipt_path(false)).starts_with("version=2\n"));
}

#[test]
fn repeats_cannot_pass_when_the_first_report_cannot_be_published() {
    for (name, mac, selection) in [("whole", false, WHOLE), ("subset", true, MAC)] {
        let f = Fixture::new(name);
        f.step(1, 100, Some(&junit(selection, &[(EARLY, ORDINARY)])), "");
        f.passes(2, &[EARLY; 3]);
        write_file(
            &f.scratch.join("steps/4/after-report"),
            r#"report="$SPEC_TREE/target/nextest/default/junit.xml"
rm -f "$report"
mkdir -p "$report"
"#,
        );

        let (code, out, err) = f.lane(mac);
        assert_eq!(code, 100, "{name}: {out}{err}");
        assert_eq!(f.run_count(), 4, "{name}: {out}{err}");
        assert!(err.contains("report"), "{name}: {out}{err}");
        assert!(!f.receipt_path(mac).exists(), "{name}: {out}{err}");
        let mut contents = fs::read_dir(f.junit_path()).expect("report path remains a directory");
        assert!(
            contents.next().is_none(),
            "{name}: moved into the directory"
        );
    }
}

#[test]
fn git_configuration_cannot_hide_untracked_files_from_repeats() {
    for (name, dirty_at_start) in [("dirty-start", true), ("dirty-after-repeats", false)] {
        let f = Fixture::new(name);
        f.git(&["config", "status.showUntrackedFiles", "no"]);
        f.step(1, 100, Some(&junit(WHOLE, &[(EARLY, ORDINARY)])), "");
        f.passes(2, &[EARLY; 3]);
        if dirty_at_start {
            write_file(&f.repo.join("untracked"), "untracked\n");
        } else {
            write_file(
                &f.scratch.join("steps/4/after-report"),
                "printf 'untracked\\n' >\"$SPEC_TREE/untracked\"\n",
            );
        }

        let (code, out, err) = f.lane(false);
        assert_eq!(code, 100, "{name}: {out}{err}");
        assert_eq!(f.run_count(), if dirty_at_start { 1 } else { 4 }, "{name}");
        assert!(err.contains("clean"), "{name}: {out}{err}");
        assert!(!f.trace().lines().any(|line| line == "doctests"));
        assert!(!f.receipt_path(false).exists(), "{name}: {out}{err}");
    }
}

#[test]
fn a_relative_scratch_base_keeps_the_first_report_available() {
    let f = Fixture::new("relative-scratch");
    let first = junit(WHOLE, &[(EARLY, ORDINARY)]);
    f.step(1, 100, Some(&first), "");
    f.passes(2, &[EARLY; 3]);
    fs::create_dir_all(f.repo.join("target/scratch")).expect("relative scratch base");

    let (code, out, err) = f.run("just", &["test"], &[("AE_TEST_TMPDIR", "target/scratch")]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(f.run_count(), 4, "{out}{err}");
    assert_eq!(read(&f.junit_path()), first);
    assert!(read(&f.receipt_path(false)).starts_with("version=2\n"));
}

#[test]
fn inherited_nextest_retries_cannot_hide_a_first_failure() {
    for (name, recipe, selection, os) in [
        ("no-built-in-whole", "test", WHOLE, ""),
        ("no-built-in-subset", "test-macos", MAC, "Darwin"),
    ] {
        let f = Fixture::new(name);
        f.step(
            1,
            100,
            Some(&junit(selection, &[(EARLY, ORDINARY)])),
            "flake",
        );
        f.passes(2, &[EARLY; 3]);
        let (code, out, err) = f.run(
            "just",
            &[recipe],
            &[
                ("SPEC_OS", os),
                ("NEXTEST_RETRIES", "1"),
                ("NEXTEST_FLAKY_RESULT", "pass"),
            ],
        );
        assert_eq!(code, 0, "{out}{err}");
        assert_eq!(f.run_count(), 4, "{out}{err}");
        let receipt = read(&f.receipt_path(!os.is_empty()));
        assert!(
            receipt.ends_with("repeated=1\nrepeated_tests=ae::it gate::alpha\n"),
            "{receipt}"
        );
    }
}

#[test]
fn a_detected_leak_can_pass_the_first_run_but_cannot_pass_a_repeat() {
    let first = junit(WHOLE, &[(EARLY, ORDINARY)]);
    let f = Fixture::new("initial-leak");
    f.step(1, 100, Some(&first), "leak-side");
    f.passes(2, &[EARLY; 3]);
    let (code, out, err) = f.lane(false);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(f.run_count(), 4);
    assert!(
        err.contains("LEAK [fixture] ae::it gate::same_extra"),
        "{out}{err}"
    );
    assert!(
        read(&f.receipt_path(false)).ends_with("repeated=1\nrepeated_tests=ae::it gate::alpha\n")
    );

    let f = Fixture::new("repeat-leak");
    f.step(1, 100, Some(&first), "");
    f.step(2, 0, Some(&junit(&[EARLY], &[])), "leak");
    f.passes(3, &[EARLY; 2]);
    let (code, out, err) = f.lane(false);
    assert_eq!(code, 100, "{out}{err}");
    assert!(err.contains("LEAK"), "{out}{err}");
    assert_eq!(f.run_count(), 2);
    assert!(!f.trace().lines().any(|line| line == "doctests"));
    assert_eq!(read(&f.junit_path()), first);
    assert!(!f.receipt_path(false).exists());
}

#[test]
fn the_first_bad_repeat_stops_the_lane_and_preserves_the_original_report() {
    let first = junit(WHOLE, &[(EARLY, ORDINARY)]);
    let correct = junit(&[EARLY], &[]);
    let zero = junit(&[], &[]);
    let foreign = junit(&[SAME], &[]);
    let failure = junit(&[EARLY], &[(EARLY, ORDINARY)]);
    for (index, (at, code, report)) in [
        (3, 0, Some(zero.as_str())),
        (3, 0, Some(foreign.as_str())),
        (3, 0, Some(failure.as_str())),
        (3, 0, None),
        (3, 77, Some(correct.as_str())),
        (3, 200, Some(correct.as_str())),
        (4, 0, Some(failure.as_str())),
    ]
    .into_iter()
    .enumerate()
    {
        let f = Fixture::new(&format!("b{index}"));
        f.step(1, 100, Some(&first), "");
        for step in 2..=4 {
            if step == at {
                f.step(step, code, report, "");
            } else {
                f.passes(step, &[EARLY]);
            }
        }
        let (status, out, err) = f.lane(false);
        assert_eq!(status, 100, "{out}{err}");
        assert_eq!(f.run_count(), at, "{out}{err}");
        assert!(!f.trace().contains("stale-repeat-report"));
        assert!(!f.trace().lines().any(|line| line == "doctests"));
        assert!(!f.receipt_path(false).exists());
        assert_eq!(read(&f.junit_path()), first);
    }
}

#[test]
fn a_signal_during_a_repeat_preserves_the_first_report_and_its_status() {
    let f = Fixture::new("term");
    let first = junit(WHOLE, &[(UNIT, ORDINARY)]);
    f.step(1, 100, Some(&first), "");
    // TERM kills the nextest child. This exercises the child's signal result.
    f.step(2, 0, None, "term");
    f.passes(3, &[UNIT, UNIT]);
    let (status, out, err) = f.lane(false);
    assert_eq!(status, 143, "{out}{err}");
    assert_eq!(f.run_count(), 2, "{out}{err}");
    assert!(!f.trace().lines().any(|line| line == "doctests"));
    assert!(!f.receipt_path(false).exists());
    assert_eq!(read(&f.junit_path()), first);
}

#[test]
fn repeated_passes_cannot_prove_changed_binaries_or_checkout() {
    let first = junit(WHOLE, &[(SAME, ORDINARY)]);
    let pass = junit(&[SAME], &[]);
    for (index, (action, at, calls)) in [
        ("dirty", 1, 1),
        ("dirty", 2, 2),
        ("move", 3, 3),
        ("dirty", 4, 4),
        ("replace-unit", 3, 4),
        ("replace-product", 4, 4),
    ]
    .into_iter()
    .enumerate()
    {
        let f = Fixture::new(&format!("change{index}"));
        let receipt = f.receipt_path(false);
        let initial_action = if at == 1 { action } else { "" };
        f.step(1, 100, Some(&first), initial_action);
        f.passes(2, &[SAME; 3]);
        if at != 1 {
            f.step(at, 0, Some(&pass), action);
        }
        let (status, out, err) = f.lane(false);
        assert_eq!(status, 100, "{action}: {out}{err}");
        if action.starts_with("replace-") {
            assert!(
                (at..=calls).contains(&f.run_count()),
                "{action}: {out}{err}"
            );
        } else {
            assert_eq!(f.run_count(), calls, "{action}: {out}{err}");
        }
        assert!(
            !f.trace().lines().any(|line| line == "doctests"),
            "{action}"
        );
        assert!(!receipt.exists(), "{action}");
        assert_eq!(read(&f.junit_path()), first, "{action}");
    }
}

impl Fixture {
    fn checksum(&self, path: &Path) -> String {
        let out = passed(self.run(
            "sh",
            &[
                "-c",
                "if command -v sha256sum >/dev/null; then sha256sum \"$1\"; else shasum -a 256 \"$1\"; fi",
                "checksum",
                path.to_str().expect("checksum path"),
            ],
            &[],
        ));
        out.split_whitespace().next().expect("checksum").to_owned()
    }

    fn whole_v1(&self) -> String {
        let head = self.git(&["rev-parse", "HEAD"]);
        let tree = self.tree();
        let lock = self.checksum(&self.repo.join("Cargo.lock"));
        let toolchain = self.checksum(&self.repo.join("rust-toolchain.toml"));
        let nextest = read(&self.scratch.join("nextest"));
        let inventory = "a".repeat(64);
        format!(
            "version=1\ntree={tree}\nhead={head}\nlock_hash={lock}\ntoolchain_pin={toolchain}\n\
             rustc=rustc 1.97.1 (fixture)\nnextest=cargo-nextest {nextest}\ntmux=tmux 3.5\n\
             harness=claude=absent;codex=absent;gemini=absent;agy=absent;grok=absent;muse=absent;opencode=absent\n\
             inventory={inventory}\ninventory_count=5\nscratch=fixture\nhost=whole-fixture\ntime=2026-01-02T11:59:00Z\n"
        )
    }

    fn mac_v1(&self, host: &str) -> String {
        let head = self.git(&["rev-parse", "HEAD"]);
        let tree = self.tree();
        let toolchain = self.checksum(&self.repo.join("rust-toolchain.toml"));
        let subset = self.checksum(&self.repo.join(".config/macos-subset"));
        format!(
            "kind=macos-subset\nversion=1\ntree={tree}\nhead={head}\nhost={host}\nos=Darwin\n\
             arch=arm64\ntmux=tmux 3.5\nsubset_hash={subset}\ntoolchain_pin={toolchain}\ntime=2026-01-02T11:59:00Z\n"
        )
    }

    fn inputs(&self, suite: &str, subset: &str) {
        for (dir, receipt, host) in [
            ("suite", suite, "whole-fixture"),
            ("mac", subset, "subset-fixture"),
        ] {
            write_file(&self.scratch.join(format!("proof/{dir}/receipt")), receipt);
            write_file(
                &self.scratch.join(format!("proof/{dir}/host")),
                format!("{host}\n"),
            );
        }
    }

    fn release_origin(&self) {
        self.git(&["tag", &format!("v{OLD}")]);
        let remote = self.scratch.join("origin.git");
        self.git(&[
            "clone",
            "-q",
            "--bare",
            ".",
            remote.to_str().expect("origin path"),
        ]);
        self.git(&[
            "remote",
            "add",
            "origin",
            remote.to_str().expect("origin path"),
        ]);
    }

    fn prepare(&self) -> (i32, String, String) {
        let input = format!("proof={}", self.scratch.join("proof").display());
        self.run("just", &["release-prepare", &input], &[])
    }

    fn prove(&self) -> (i32, String, String) {
        let remote = self.scratch.join("remote");
        let record = format!("record={}", self.scratch.join("proof-line").display());
        self.run(
            "just",
            &["release-proof", &record],
            &[
                ("SPEC_OS", "Darwin"),
                ("AE_RELEASE_HP", "proof@example.invalid"),
                (
                    "AE_RELEASE_HP_ROOT",
                    remote.to_str().expect("remote fixture path"),
                ),
            ],
        )
    }

    fn remote_receipt(&self, name: &str, body: &str) {
        write_file(
            &self.scratch.join("remote/.local/gate-receipts").join(name),
            body,
        );
    }

    fn merge_receipt(&self, base: &str, base_tree: &str) {
        let head = self.git(&["rev-parse", "HEAD"]);
        let tree = self.tree();
        let lock = self.checksum(&self.repo.join("Cargo.lock"));
        let toolchain = self.checksum(&self.repo.join("rust-toolchain.toml"));
        let nextest = read(&self.scratch.join("nextest"));
        let body = format!(
            "kind=merge-gate\nversion=1\ntree={tree}\nhead={head}\nbase={base}\nbase_tree={base_tree}\n\
             verdict=subset\nselected=3\nnot_selected=2\nlock_hash={lock}\ntoolchain_pin={toolchain}\n\
             rustc=rustc 1.97.1 (fixture)\nnextest=cargo-nextest {nextest}\nhost=whole-fixture\ntime=2026-01-02T11:59:00Z\n"
        );
        self.remote_receipt(&format!("merge-{tree}"), &body);
    }

    fn proof_prefix(&self) -> String {
        format!("Release proof: hp whole receipt of {}", self.tree())
    }

    fn make_bump(&self, marker: &str) -> String {
        self.version(NEW);
        write_file(
            &self.repo.join("CHANGELOG.md"),
            format!(
                "# Changelog\n\n## [v{NEW}] - 2026-01-02\n{marker}\n\n- A new change.\n\n{}",
                OLD_LOG
                    .strip_prefix("# Changelog\n\n")
                    .expect("old changelog")
            ),
        );
        self.commit(&format!("chore(release): v{NEW}"))
    }

    fn proof_record(&self) -> String {
        read(&self.scratch.join("proof-line"))
    }

    fn bundles(&self) {
        let dir = self.repo.join("dist");
        let mut manifest = format!(
            "commit={}\ntree={}\n",
            self.git(&["rev-parse", "HEAD"]),
            self.tree()
        );
        for platform in ["darwin-arm64", "linux-x86_64-musl"] {
            let mut core = vec![0_u8; 64];
            if platform == "darwin-arm64" {
                core[..8].copy_from_slice(b"\xcf\xfa\xed\xfe\x0c\0\0\x01");
            } else {
                core[..6].copy_from_slice(b"\x7fELF\x02\x01");
                core[18] = 62;
            }
            core.extend_from_slice(NEW.as_bytes());
            let name = format!("ae-{NEW}-{platform}");
            let members = dir.join(&name);
            let bin = members.join("ae-core");
            let install = members.join("install");
            write_file(&bin, core);
            write_file(&install, read(&self.repo.join("install")));
            let sums = members.join("SHA256SUMS");
            write_file(
                &sums,
                format!(
                    "{}  ae-core\n{}  install\n",
                    self.checksum(&bin),
                    self.checksum(&install)
                ),
            );
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).expect("core mode");
            fs::set_permissions(&install, fs::Permissions::from_mode(0o555)).expect("install mode");
            fs::set_permissions(&sums, fs::Permissions::from_mode(0o444)).expect("sums mode");
            fs::set_permissions(&members, fs::Permissions::from_mode(0o555))
                .expect("directory mode");
            passed(self.run("bash", &["-c", TAR, "tar-fixture", &name], &[]));
            fs::set_permissions(&members, fs::Permissions::from_mode(0o755)).expect("cleanup mode");
            fs::remove_dir_all(&members).expect("remove archived fixture files");
            let archive = format!("{name}.tar.gz");
            writeln!(
                manifest,
                "{}  {archive}",
                self.checksum(&dir.join(&archive))
            )
            .expect("manifest");
        }
        write_file(&dir.join("manifest"), manifest);
    }

    fn verify(&self) -> (i32, String, String) {
        let args = format!("bundles={}", self.repo.join("dist").display());
        self.run("just", &["release-verify", &args], &[])
    }
}

const TAR: &str = r#"set -euo pipefail
cd dist
if tar --version | grep -qi bsdtar; then
    owners=(--uid 0 --gid 0 --uname root --gname root --no-mac-metadata)
else
    owners=(--owner=root:0 --group=root:0)
fi
COPYFILE_DISABLE=1 tar --format ustar --no-xattrs "${owners[@]}" -cf - "$1" | gzip -n >"$1.tar.gz"
"#;

const REPEATED: &str = "; repeated 3 times after one failure: ";
const LINUX: &str = "Linux ae gate::same, ae::it gate::alpha";
const MACOS: &str = "macOS ae::it gate::same";
const LINUX_NAMES: &str = "ae gate::same;ae::it gate::alpha";
const MAC_NAMES: &str = "ae::it gate::same";

#[test]
fn the_local_release_override_refuses_cached_and_new_repeats() {
    let f = Fixture::new("local-proof");
    // The override is human-only outside this isolated fixture.
    let record = f.scratch.join("local-record");
    let arg = format!("record={}", record.display());
    let local_proof = || {
        f.run(
            "just",
            &["release-proof", &arg],
            &[("AE_RELEASE_HP", "local"), ("SPEC_OS", "Darwin")],
        )
    };
    f.step(1, 0, Some(&junit(WHOLE, &[])), "");
    passed(f.run("just", &["test"], &[("SPEC_OS", "Darwin")]));
    let receipt_path = f.receipt_path(false);
    let v1 = read(&receipt_path);
    f.reset_trace();
    passed(local_proof());
    assert!(read(&record).starts_with("Release proof: DEVIATION"));
    assert_eq!(f.run_count(), 0, "reuse the ordinary local receipt");
    fs::remove_file(&record).expect("remove the control record");

    write_file(&receipt_path, with_repeats(&v1, 1, MAC_NAMES));
    let (code, out, err) = local_proof();
    assert_ne!(code, 0, "{out}{err}");
    assert!(
        err.lines()
            .any(|line| line.contains("release-proof: refused:") && line.contains("repeat")),
        "explain why the receipt cannot be used: {out}{err}"
    );
    assert_eq!(f.run_count(), 0, "do not replace the refused receipt");
    assert!(!record.exists());

    fs::remove_file(receipt_path).expect("remove the cached receipt");
    f.step(1, 100, Some(&junit(WHOLE, &[(SAME, ORDINARY)])), "");
    f.passes(2, &[SAME; 3]);
    let (code, out, err) = local_proof();
    assert_ne!(code, 0, "{out}{err}");
    assert!(
        err.lines()
            .any(|line| line.contains("release-proof: refused:") && line.contains("repeat")),
        "explain why the new run cannot be used: {out}{err}"
    );
    assert!(f.run_count() > 0, "the fresh case must reach nextest");
    assert!(!record.exists());
}

#[test]
fn the_two_proof_entry_points_disclose_each_platforms_exact_repeated_tests() {
    for (index, (linux, mac, suffix)) in [
        (false, false, String::new()),
        (true, false, format!("{REPEATED}{LINUX}")),
        (false, true, format!("{REPEATED}{MACOS}")),
        (true, true, format!("{REPEATED}{LINUX} and {MACOS}")),
    ]
    .into_iter()
    .enumerate()
    {
        let f = Fixture::new(&format!("marker{index}"));
        let prefix = f.proof_prefix();
        let expected = format!("{prefix}{suffix}");
        let mut suite = f.whole_v1();
        let mut subset = f.mac_v1("subset-fixture");
        if linux {
            suite = with_repeats(&suite, 2, LINUX_NAMES);
        }
        if mac {
            subset = with_repeats(&subset, 1, MAC_NAMES);
        }
        f.remote_receipt(&f.tree(), &suite);
        write_file(
            &f.receipt_path(true),
            subset.replace("subset-fixture", "local-fixture"),
        );
        passed(f.prove());
        assert_eq!(f.proof_record(), format!("{expected}\n"));
        assert_eq!(f.run_count(), 0, "reuse the macOS receipt");

        f.release_origin();
        f.inputs(&suite, &subset);
        passed(f.prepare());
        let candidate = format!("release-candidate-v{NEW}");
        let bump = f.git(&["rev-parse", &candidate]);
        let changelog = f.git(&["show", &format!("{bump}:CHANGELOG.md")]);
        let mut lines = changelog
            .lines()
            .skip_while(|line| !line.starts_with("## ["));
        assert_eq!(lines.next(), Some("## [v2026.1.2] - 2026-01-02"));
        assert_eq!(lines.next(), Some(expected.as_str()));
        let notes = read(&f.repo.join(format!("dist/RELEASE_NOTES-{bump}.md")));
        assert_eq!(notes.lines().next(), Some(expected.as_str()));
    }
}

#[test]
fn receipt_readers_refuse_bad_repeat_fields_on_either_platform() {
    let f = Fixture::new("rd");
    f.release_origin();
    let suite = f.whole_v1();
    let mac = f.mac_v1("subset-fixture");
    let long_name = format!("repeated=1\nrepeated_tests=ae {}\n", "a".repeat(254));
    let mutants = [
        ("other version", "version=3", "", false),
        ("v1 extension", "version=1", "repeated=1\n", false),
        ("both fields missing", "version=2", "", false),
        ("one missing field", "version=2", "repeated=1\n", false),
        (
            "wrong count",
            "version=2",
            "repeated=2\nrepeated_tests=ae gate::same\n",
            false,
        ),
        ("zero", "version=2", "repeated=0\nrepeated_tests=\n", false),
        (
            "duplicate",
            "version=2",
            "repeated=2\nrepeated_tests=ae gate::same;ae gate::same\n",
            false,
        ),
        (
            "unsorted",
            "version=2",
            "repeated=2\nrepeated_tests=ae::it gate::alpha;ae gate::same\n",
            false,
        ),
        (
            "invalid name",
            "version=2",
            "repeated=1\nrepeated_tests=ae gate::same+suffix\n",
            false,
        ),
        (
            "extra separator",
            "version=2",
            "repeated=1\nrepeated_tests=ae gate::same;\n",
            false,
        ),
        ("257-byte name", "version=2", long_name.as_str(), false),
        ("oversize", "version=2", "", true),
    ];
    for (case, version, tail, oversized) in mutants {
        let bad = |v1: &str| {
            let tail = if oversized {
                format!("repeated=1\nrepeated_tests=ae {}\n", "a".repeat(8192))
            } else {
                tail.to_owned()
            };
            format!("{}{tail}", v1.replacen("version=1", version, 1))
        };
        for (half, left, right) in [
            ("suite", bad(&suite), mac.clone()),
            ("mac", suite.clone(), bad(&mac)),
        ] {
            f.inputs(&left, &right);
            let (code, out, err) = f.prepare();
            assert_eq!(code, 1, "{half}/{case}: {out}{err}");
            assert!(
                err.contains(&format!("the {half} receipt")),
                "{half}/{case}: {out}{err}"
            );
        }
    }
    let (_, out, _) = f.run("git", &["branch", "--list", "release-candidate-*"], &[]);
    assert!(out.trim().is_empty(), "{out}");
}

#[test]
fn a_canonical_release_and_its_bundles_accept_a_well_formed_repeat_line() {
    let f = Fixture::new("canon");
    let marker = format!("{}{REPEATED}{LINUX} and {MACOS}", f.proof_prefix());
    f.make_bump(&marker);
    f.bundles();
    let out = passed(f.verify());
    assert!(out.contains("both bundles"), "{out}");
    let manifest = read(&f.repo.join("dist/manifest"));
    let sums = read(&f.repo.join("dist/SHA256SUMS"));
    assert_eq!(sums.lines().count(), 2);
    assert_eq!(
        sums.lines().collect::<Vec<_>>(),
        manifest.lines().skip(2).collect::<Vec<_>>()
    );
}

#[test]
fn a_repeat_marker_still_binds_to_the_parent_tree_and_rejects_near_misses() {
    let seed = Fixture::new("prefix");
    let prefix = seed.proof_prefix();
    let wrong = "1".repeat(40);
    for (index, marker) in [
        format!("{prefix}{REPEATED}Linux"),
        format!("{prefix}{REPEATED}Linux ae gate::a, ae gate::b, ae gate::c, ae gate::d"),
        format!("{prefix}{REPEATED}Linux ae gate::a, ae gate::a"),
        format!("{prefix}{REPEATED}Linux ae gate::b, ae gate::a"),
        format!("{prefix}{REPEATED}{MACOS} and {LINUX}"),
        format!("{prefix}; repeated 2 times after one failure: {LINUX}"),
        format!("{prefix}{REPEATED}Linux ae {}", "a".repeat(254)),
        format!("Release proof: hp whole receipt of {wrong}{REPEATED}{LINUX}"),
    ]
    .into_iter()
    .enumerate()
    {
        let f = Fixture::new(&format!("near{index}"));
        assert_eq!(
            f.proof_prefix(),
            prefix,
            "fixtures start with the same tree"
        );
        f.make_bump(&marker);
        let (code, _, err) = f.verify();
        assert_eq!(code, 1, "{marker}: {err}");
        assert!(
            err.contains("not a canonical release commit"),
            "{marker}: {err}"
        );
    }
}

#[test]
fn a_repeated_whole_receipt_cannot_be_a_merge_gate_base() {
    let f = Fixture::new("base");
    let base = f.git(&["rev-parse", "HEAD"]);
    let base_tree = f.tree();
    let suite = f.whole_v1();
    write_file(&f.repo.join("change"), "delta\n");
    f.commit("ordinary change");
    f.merge_receipt(&base, &base_tree);
    write_file(&f.receipt_path(true), f.mac_v1("local-fixture"));

    f.remote_receipt(&base_tree, &suite);
    passed(f.prove());
    assert!(f.proof_record().contains("merge gate on base"));

    f.remote_receipt(&base_tree, &with_repeats(&suite, 2, LINUX_NAMES));
    let (code, out, err) = f.prove();
    assert_eq!(code, 1, "{out}{err}");
    let log = format!("{out}{err}");
    assert!(
        log.contains("repeat"),
        "name the reason the base is ineligible: {log}"
    );
}

#[test]
fn macos_only_repeats_prevent_a_release_bump_from_inheriting_whole_green() {
    let f = Fixture::new("inherit");
    let base = f.git(&["rev-parse", "HEAD"]);
    let base_tree = f.tree();
    f.remote_receipt(&base_tree, &f.whole_v1());
    let prefix = f.proof_prefix();
    f.make_bump(&format!("{prefix}{REPEATED}{MACOS}"));
    write_file(&f.repo.join("change"), "delta\n");
    f.commit("ordinary change");
    f.merge_receipt(&base, &base_tree);
    write_file(&f.receipt_path(true), f.mac_v1("local-fixture"));

    // If the bump inherited, it would be newer than the explicitly proved base.
    passed(f.prove());
    assert!(
        f.proof_record()
            .contains(&format!("merge gate on base {base}"))
    );
}

#[test]
fn a_merge_gate_proof_cannot_consume_a_repeated_macos_receipt() {
    let f = Fixture::new("mmerge");
    let base = f.git(&["rev-parse", "HEAD"]);
    let base_tree = f.tree();
    f.remote_receipt(&base_tree, &f.whole_v1());
    write_file(&f.repo.join("change"), "delta\n");
    f.commit("ordinary change");
    f.merge_receipt(&base, &base_tree);
    let mac = f.mac_v1("local-fixture");
    write_file(&f.receipt_path(true), &mac);
    passed(f.prove());

    write_file(&f.receipt_path(true), with_repeats(&mac, 1, MAC_NAMES));
    // A rerun could pass. That must not silently erase the authenticated repeats.
    f.step(1, 0, Some(&junit(MAC, &[])), "");
    let (code, out, err) = f.prove();
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(f.run_count(), 0, "{out}{err}");
    assert!(format!("{out}{err}").contains("repeat"), "{out}{err}");
}

const INVENTORY: &str = r#"#!/bin/sh
set -eu
target=$3
build='"target-directory":"'"$target"'","base-output-directories":["debug"],"non-test-binaries":{"ae":[{"name":"ae","kind":"bin-exe","path":"debug/ae","build-platform":"target"}]}'
unit='"binary-id":"ae","binary-name":"ae","package-id":"ae 2026.1.1","kind":"lib","binary-path":"'"$target"'/debug/deps/ae-00001","build-platform":"target"'
it='"binary-id":"ae::it","binary-name":"it","package-id":"ae 2026.1.1","kind":"test","binary-path":"'"$target"'/debug/deps/it-00002","build-platform":"target"'
if [ "$2" = binaries-only ]; then
    binaries='"ae":{'"$unit"'}'
    if [ "${SPEC_OMIT_IT_BINARY:-0}" = 0 ]; then
        binaries="$binaries"',"ae::it":{'"$it"'}'
    fi
    printf '{"rust-build-meta":{%s},"rust-binaries":{%s}}\n' "$build" "$binaries"
    exit 0
fi
matched='{"ignored":false,"filter-match":{"status":"matches"}}'
ignored='{"ignored":true,"filter-match":{"status":"mismatch","reason":"ignored"}}'
outside=$matched
case "$1" in
    *'test(/^(gate)::/)'*)
        outside='{"ignored":false,"filter-match":{"status":"mismatch","reason":"expression"}}' ;;
esac
cat <<JSON
{"rust-build-meta":{$build},"test-count":6,"rust-suites":{
"ae":{$unit,"package-name":"ae","cwd":"$SPEC_TREE","status":"listed","testcases":{"gate::same":$matched,"gate::ignored":$ignored}},
"ae::it":{$it,"package-name":"ae","cwd":"$SPEC_TREE","status":"listed","testcases":{"${SPEC_ALPHA_CASE:-gate::alpha}":$matched,"gate::same":$matched,"gate::same_extra":$matched,"outside::passes":$outside}}}}
JSON
"#;

fn policy_tokens(config: &str) -> Vec<String> {
    let mut chars = config.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            '#' => {
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }
            }
            '"' | '\'' => {
                let mut value = String::new();
                while let Some(ch) = chars.next() {
                    if ch == c {
                        break;
                    }
                    if ch == '\\' && c == '"' {
                        value.push(ch);
                        if let Some(escaped) = chars.next() {
                            value.push(escaped);
                        }
                    } else {
                        value.push(ch);
                    }
                }
                tokens.push(value);
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') => {
                let mut word = String::from(c);
                while let Some(ch) =
                    chars.next_if(|ch| ch.is_ascii_alphanumeric() || matches!(*ch, '_' | '-'))
                {
                    word.push(ch);
                }
                tokens.push(word);
            }
            ch if ch.is_whitespace() => {}
            _ => tokens.push(String::from(c)),
        }
    }
    tokens
}

fn recipe_retries(justfile: &str) -> Vec<(usize, &'static str)> {
    let mut findings = Vec::new();
    for (index, line) in justfile.lines().enumerate() {
        let tokens = policy_tokens(line);
        for (at, token) in tokens.iter().enumerate() {
            if token == "--retries" || token.starts_with("--retries=") {
                findings.push((index + 1, "--retries"));
            }
            if token.starts_with("NEXTEST_RETRIES=")
                || (token == "NEXTEST_RETRIES"
                    && (tokens.get(at + 1).is_some_and(|next| next == "=")
                        || tokens
                            .get(at + 1..at + 3)
                            .is_some_and(|next| next == [":", "="])))
            {
                findings.push((index + 1, "NEXTEST_RETRIES"));
            }
        }
    }
    findings
}

#[test]
fn nextest_configuration_never_retries_or_treats_a_timeout_as_a_pass() {
    fn forbidden(config: &str) -> Vec<String> {
        policy_tokens(config)
            .windows(3)
            .filter(|items| {
                items[1] == "="
                    && (items[0] == "retries" || (items[0] == "on-timeout" && items[2] == "pass"))
            })
            .map(|items| items.join(" "))
            .collect()
    }

    assert!(
        forbidden("# retries=1\nfilter = 'test(retries=1)'\nslow-timeout={ on-timeout='fail' }")
            .is_empty()
    );
    assert_eq!(
        forbidden(
            "[profile.example]\n\"retries\"=0\n[[profile.example.overrides]]\nslow-timeout={on-timeout='pass'}"
        ),
        ["retries = 0", "on-timeout = pass"]
    );
    let found = forbidden(&read(&root().join(".config/nextest.toml")));
    assert!(
        found.is_empty(),
        "nextest must expose failures and timeouts: {found:?}"
    );
    let allowed_recipes = r"test:
    # cargo nextest run --retries 2
    unset NEXTEST_RETRIES
    echo '--retries is disabled'
    cargo nextest run -E 'test(=retries_example)'
";
    assert!(recipe_retries(allowed_recipes).is_empty());
    let retrying_recipes = r#"export NEXTEST_RETRIES := "2"
test:
    cargo nextest run --retries 2
    cargo nextest run "--retries=2"
    NEXTEST_RETRIES=2 cargo nextest run
    env 'NEXTEST_RETRIES=2' cargo nextest run
"#;
    assert_eq!(
        recipe_retries(retrying_recipes),
        [
            (1, "NEXTEST_RETRIES"),
            (3, "--retries"),
            (4, "--retries"),
            (5, "NEXTEST_RETRIES"),
            (6, "NEXTEST_RETRIES"),
        ]
    );
    let justfile_retries = recipe_retries(&read(&root().join("justfile")));
    assert!(
        justfile_retries.is_empty(),
        "recipes must expose the first failure: {justfile_retries:?}"
    );
}

#[test]
fn a_macos_timeout_exits_without_repeats_or_a_receipt() {
    let f = Fixture::new("mtimeout");
    let timed_out = r#"<failure type="test timeout"/>"#;
    let first = junit(MAC, &[(EARLY, ORDINARY), (SAME, timed_out)]);
    f.step(1, 100, Some(&first), "");
    let (code, out, err) = f.lane(true);
    assert_eq!(code, 100, "{out}{err}");
    assert_eq!(f.run_count(), 1, "{out}{err}");
    assert!(!f.receipt_path(true).exists());
    assert_eq!(read(&f.junit_path()), first);
    assert_eq!(
        err.lines()
            .filter(|line| line.starts_with("repeat: refused: "))
            .count(),
        1,
        "{out}{err}"
    );
}

#[test]
fn an_older_version_one_base_can_still_prove_a_merge_after_a_repeated_whole() {
    let f = Fixture::new("older");
    let base = f.git(&["rev-parse", "HEAD"]);
    let base_tree = f.tree();
    f.remote_receipt(&base_tree, &f.whole_v1());

    write_file(&f.repo.join("change"), "first delta\n");
    f.commit("first ordinary change");
    f.remote_receipt(&f.tree(), &with_repeats(&f.whole_v1(), 2, LINUX_NAMES));

    write_file(&f.repo.join("change"), "second delta\n");
    f.commit("second ordinary change");
    f.merge_receipt(&base, &base_tree);
    write_file(&f.receipt_path(true), f.mac_v1("local-fixture"));
    passed(f.prove());
    assert!(
        f.proof_record()
            .contains(&format!("merge gate on base {base}"))
    );
}
