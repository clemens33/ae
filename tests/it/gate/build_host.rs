//! D59, relaxed by the owner on 2026-11-28: a `MacBook` that opted in never
//! builds ae; the hp and m2 do. A public user who builds from source is never
//! stopped.
//!
//! Releases and whole gates that ran on the `MacBook` filled `target/` there until
//! the disk was full. `_build-host` refuses only when both hold: the main
//! checkout holds the marker file `.local/build-host-refuse` (this machine's
//! opt-in), and `pmset -g batt` names an internal battery. It is silent
//! everywhere else. Pinned here:
//!
//! - every recipe that compiles or runs the workspace, directly or through a
//!   recipe that does, refuses before any cargo call of its own runs. The set
//!   is DERIVED from the justfile text, so a new such recipe is covered or the
//!   test is red. `install` is the one exception: it never meets the guard;
//! - the lightweight recipes (the bash lane, formatting, the lane lock and the
//!   like) never reach the guard;
//! - the detector refuses an opted-in Mac whose `pmset -g batt` names an
//!   internal battery and nothing else: no marker, an unreadable marker, a
//!   marker in a linked worktree only, no repository, a Mac mini, a failed or
//!   unreadable `pmset`, no `pmset` at all and the human override all pass;
//! - the refusal names the main checkout's marker file, also when it runs in a
//!   linked worktree or under an exported `CDPATH`;
//! - every derived recipe, run for real in a scratch copy, refuses before any
//!   tool it would drive runs;
//! - the three recipes the owner admits on the `MacBook` in part (owner ruling
//!   D57: `test-macos`, `_tmux-isolated`, `release-proof`) open with
//!   `{{ BUILD_HOST_ADMIT }}`, which is the guard's own text in a function, and
//!   no other recipe does; with no admitted argument each still refuses.
//!
//! LIMIT. The derivation reads recipe bodies, the dependency headers and the
//! `{{ VARIABLE }}` shell texts, and it follows a `just <recipe>` that is not
//! inside quotes. A build reached through a script file is not seen: the
//! justfile runs none.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::{bare_word_at, justfile_variable, read, recipe_text, root};
use crate::cli::OwnedScratch;
use crate::parity::Invocation;
use crate::parity::capture::ExitOutcome;
use crate::parity::capture::raw;

const GUARD: &str = "_build-host";

/// The guard's shell text as a recipe body names it: `_build-host` is this and
/// nothing else, and `release` opens with it.
const GUARD_TEXT: &str = "{{ BUILD_HOST }}";

/// The text the partly admitted recipes open with instead: it defines the
/// guard as `build_host_guard`, from `BUILD_HOST` itself, and refuses what the
/// owner did not admit on the `MacBook`.
const ADMISSION_TEXT: &str = "{{ BUILD_HOST_ADMIT }}";

/// The assignment that makes the admission the guard's own text: one line.
const ADMISSION_LINE: &str =
    "BUILD_HOST_ADMIT := \"build_host_guard() {\\n\" + BUILD_HOST + \"}\\n\" + '''";

/// The recipes that open with [`ADMISSION_TEXT`] (owner ruling D57).
const ADMITTED: [&str; 3] = ["_tmux-isolated", "release-proof", "test-macos"];

/// What the guard says first.
const REFUSAL: &str = "build-host: refused: ";

/// The marker file, relative to the main checkout: this machine's opt-in to
/// the refusal. The lead creates it on the `MacBook`; a public checkout has none.
const MARKER: &str = ".local/build-host-refuse";

/// What the refusal says the marker is, so a reader knows where the rule
/// comes from and how to undo it.
const OPT_IN: &str = "this machine's opt-in";

/// The recipes that build and never meet the guard: whoever builds ae from
/// source installs it on any machine.
const UNGUARDED: [&str; 1] = ["install"];

/// The recipes that compile or run the workspace today. The derivation must
/// still find each: a detector that goes blind cannot pass.
const BUILDS: [&str; 27] = [
    "_linux-gate",
    "_pre-test",
    "_tmux-isolated",
    "bundles",
    "guards",
    "harness-smoke",
    "install",
    "pre",
    "release",
    "release-proof",
    "rust-build-release",
    "rust-check",
    "rust-cov",
    "rust-fuzz",
    "rust-fuzz-all",
    "rust-fuzz-check",
    "rust-linux",
    "rust-linux-26",
    "rust-lint",
    "rust-mutants",
    "rust-stress",
    "rust-test",
    "rust-watch",
    "test",
    "test-affected",
    "test-macos",
    "web-smoke",
];

/// What stays allowed on the `MacBook`: nothing here compiles the workspace.
const LIGHT: [&str; 11] = [
    "check",
    "format",
    "format-check",
    "lane-lock",
    "lint",
    "rust-deny",
    "rust-fmt",
    "rust-fmt-check",
    "rust-prune",
    "rust-setup",
    "rust-vet",
];

/// The arguments a derived recipe needs before `just` will run it.
const ARGUMENTS: [(&str, &[&str]); 4] = [
    ("_linux-gate", &["linux", "image", "off"]),
    ("_tmux-isolated", &["test"]),
    ("rust-fuzz", &["target=config_parse"]),
    ("rust-stress", &["test(=a)"]),
];

/// The tools a build recipe drives. Each is a stub that only records its call.
/// `chrome` stands in for the browser `web-smoke` asks for first.
const DRIVEN: [&str; 11] = [
    "bacon", "cargo", "chrome", "curl", "docker", "gh", "rsync", "rustup", "scp", "ssh", "tmux",
];

/// What `pmset -g batt` prints on the `MacBook`, as measured on it.
const MACBOOK: &str = "Now drawing from 'AC Power'\n \
     -InternalBattery-0 (id=25296995)\t96%; charging; 0:27 remaining present: true";

/// What it prints on m2, a Mac mini.
const MAC_MINI: &str = "Now drawing from 'AC Power'";

// ── The derivation ───────────────────────────────────────────────────

struct Recipe {
    /// The recipe's dependencies, in the order `just` runs them.
    deps: Vec<String>,
    /// The code of its body: comments dropped, `{{ VARIABLE }}` texts expanded.
    code: Vec<String>,
    /// The guard's text is the first command of its body.
    opens_with_guard: bool,
    /// The admission's text is the first command of its body.
    opens_with_admission: bool,
}

/// The name and the dependencies of a recipe header line, or `None` for any
/// other line: a comment, an assignment, a setting or an attribute.
fn header(line: &str) -> Option<(String, Vec<String>)> {
    if !line.starts_with(|first: char| first.is_ascii_alphabetic() || "_@".contains(first)) {
        return None;
    }
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(at, ch)| {
        quoted ^= ch == '"';
        (ch == ':' && !quoted).then_some(at)
    })?;
    if line[colon + 1..].starts_with('=') {
        return None;
    }
    let name = line[..colon].split_whitespace().next()?;
    if ["set", "export", "import", "alias", "mod"].contains(&name) {
        return None;
    }
    let mut deps = Vec::new();
    let mut rest = line[colon + 1..].trim_start();
    while !rest.is_empty() && !rest.starts_with("&&") {
        let (word, after) = match rest.strip_prefix('(') {
            Some(call) => {
                let (inside, after) = call.split_once(')')?;
                (inside.split_whitespace().next()?, after)
            }
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        deps.push(word.to_owned());
        rest = after.trim_start();
    }
    Some((name.trim_start_matches('@').to_owned(), deps))
}

/// Every recipe of `justfile` by name.
fn recipes(justfile: &str) -> BTreeMap<String, Recipe> {
    let mut found = BTreeMap::new();
    let mut in_text = false;
    for line in justfile.lines() {
        if in_text {
            in_text = !line.starts_with("'''");
            continue;
        }
        if line.ends_with(":= '''") {
            in_text = true;
            continue;
        }
        let Some((name, deps)) = header(line) else {
            continue;
        };
        let body = recipe_text(justfile, line);
        let first = body
            .iter()
            .find(|text| *text != "set -euo pipefail")
            .cloned();
        let opens_with_guard = first.as_deref() == Some(GUARD_TEXT);
        let opens_with_admission = first.as_deref() == Some(ADMISSION_TEXT);
        let mut code = Vec::new();
        for text in body {
            let variable = text
                .strip_prefix("{{ ")
                .and_then(|rest| rest.strip_suffix(" }}"))
                .map(|variable| justfile_variable(justfile, variable))
                .filter(|body| !body.is_empty());
            match variable {
                Some(body) => code.extend(
                    body.lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty() && !line.starts_with('#'))
                        .map(str::to_owned),
                ),
                None => code.push(text),
            }
        }
        let recipe = Recipe {
            deps,
            code,
            opens_with_guard,
            opens_with_admission,
        };
        found.insert(name, recipe);
    }
    found
}

/// The words after each bare `cargo` of `line`: the toolchain override dropped,
/// the quotes and brackets around each word trimmed.
fn cargo_words(line: &str) -> Vec<Vec<String>> {
    let line = line.replace("{{ ", "{{").replace(" }}", "}}");
    line.match_indices("cargo")
        .filter(|(at, _)| bare_word_at(&line, *at, "cargo"))
        .map(|(at, word)| {
            line[at + word.len()..]
                .split_whitespace()
                .skip_while(|word| word.starts_with('+'))
                .map(|word| word.trim_matches(|ch| "\"'();".contains(ch)).to_owned())
                .collect()
        })
        .collect()
}

/// Whether the cargo call with these words compiles or runs a package.
fn compiles(words: &[String], line: &str) -> bool {
    let first = words.first().map_or("", String::as_str);
    let second = words.get(1).map_or("", String::as_str);
    if second == "--version" {
        return false;
    }
    match first {
        "b" | "bench" | "build" | "c" | "check" | "clippy" | "d" | "doc" | "fix" | "llvm-cov"
        | "miri" | "mutants" | "package" | "publish" | "r" | "run" | "rustc" | "rustdoc" | "t"
        | "test" | "watch" => true,
        "nextest" => ["archive", "list", "r", "run"].contains(&second),
        "fuzz" => ["build", "check", "cmin", "coverage", "run", "tmin"].contains(&second),
        "install" => line.contains("--path"),
        _ => false,
    }
}

fn builds_itself(recipe: &Recipe) -> bool {
    recipe.code.iter().any(|line| {
        line.split_whitespace().next() == Some("bacon")
            || cargo_words(line).iter().any(|words| compiles(words, line))
    })
}

/// The recipes the body runs through `just`. A name inside quotes, as one line
/// opens them, is a message, not a call.
fn calls(recipe: &Recipe) -> Vec<String> {
    let mut found = Vec::new();
    for line in &recipe.code {
        for (at, word) in line.match_indices("just ") {
            let quoted = ['"', '\'']
                .iter()
                .any(|quote| line[..at].matches(*quote).count() % 2 == 1);
            if quoted || !bare_word_at(line, at, "just") {
                continue;
            }
            if let Some(name) = line[at + word.len()..].split_whitespace().next() {
                found.push(name.trim_matches(|ch| "\"');".contains(ch)).to_owned());
            }
        }
    }
    found
}

/// The recipes that compile or run the workspace, directly or through a recipe
/// that does.
fn building(recipes: &BTreeMap<String, Recipe>) -> BTreeSet<String> {
    let mut found: BTreeSet<String> = recipes
        .iter()
        .filter(|(_, recipe)| builds_itself(recipe))
        .map(|(name, _)| name.clone())
        .collect();
    loop {
        let more: Vec<String> = recipes
            .iter()
            .filter(|(name, recipe)| {
                !found.contains(*name)
                    && recipe
                        .deps
                        .iter()
                        .cloned()
                        .chain(calls(recipe))
                        .any(|other| found.contains(&other))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

/// Whether `name` reaches the guard before any command that could build: its
/// first dependency is the guard or is itself covered (`just` runs dependencies
/// first, in order), or it has no dependency and either its body opens with the
/// guard's text, or it is one of the [`ADMITTED`] recipes and opens with the
/// admission's, or it names no cargo at all and every building recipe it calls
/// is covered.
fn covered(
    recipes: &BTreeMap<String, Recipe>,
    built: &BTreeSet<String>,
    name: &str,
    depth: usize,
) -> bool {
    let Some(recipe) = recipes.get(name) else {
        return false;
    };
    if depth > recipes.len() {
        return false;
    }
    if let Some(first) = recipe.deps.first() {
        return first == GUARD || covered(recipes, built, first, depth + 1);
    }
    if recipe.opens_with_guard || (recipe.opens_with_admission && ADMITTED.contains(&name)) {
        return true;
    }
    let delegates: Vec<String> = calls(recipe)
        .into_iter()
        .filter(|other| built.contains(other))
        .collect();
    !delegates.is_empty()
        && recipe.code.iter().all(|line| cargo_words(line).is_empty())
        && delegates
            .iter()
            .all(|other| covered(recipes, built, other, depth + 1))
}

/// The building recipes that could build before they meet the guard.
fn uncovered(justfile: &str) -> Vec<String> {
    let all = recipes(justfile);
    let built = building(&all);
    built
        .iter()
        .filter(|name| !covered(&all, &built, name, 0))
        .cloned()
        .collect()
}

/// Whether `name` runs the guard anywhere: in its dependency tree or its body.
fn reaches_guard(recipes: &BTreeMap<String, Recipe>, name: &str) -> bool {
    name == GUARD
        || recipes.get(name).is_some_and(|recipe| {
            recipe.opens_with_guard
                || recipe.opens_with_admission
                || recipe
                    .deps
                    .iter()
                    .cloned()
                    .chain(calls(recipe))
                    .any(|other| other != name && reaches_guard(recipes, &other))
        })
}

#[test]
fn every_recipe_that_builds_the_workspace_refuses_on_the_macbook_first() {
    let justfile = read(&root().join("justfile"));
    let all = recipes(&justfile);
    let built = building(&all);
    let blind: Vec<&&str> = BUILDS
        .iter()
        .filter(|name| !built.contains(**name))
        .collect();
    assert!(
        blind.is_empty(),
        "the scan must see each recipe that builds today; it misses {blind:?} in {built:?}"
    );
    let open: Vec<String> = uncovered(&justfile)
        .into_iter()
        .filter(|name| !UNGUARDED.contains(&name.as_str()))
        .collect();
    assert!(
        open.is_empty(),
        "these recipes compile or run the workspace and can do so before `{GUARD}`: {open:?}. \
         Name `{GUARD}` as the first dependency, so a MacBook refuses before any cargo call"
    );
    for name in LIGHT {
        assert!(
            all.contains_key(name),
            "the justfile has no recipe `{name}`"
        );
        assert!(
            !built.contains(name) && !reaches_guard(&all, name),
            "`{name}` builds nothing and stays allowed on the MacBook"
        );
    }
}

#[test]
fn the_admission_is_the_guard_in_a_function_and_opens_only_the_admitted_recipes() {
    let justfile = read(&root().join("justfile"));
    let assignments: Vec<&str> = justfile
        .lines()
        .filter(|line| line.starts_with("BUILD_HOST_ADMIT :="))
        .collect();
    assert_eq!(
        assignments,
        [ADMISSION_LINE],
        "the admission defines its guard from `BUILD_HOST` itself, never from a copy"
    );
    let all = recipes(&justfile);
    let opening: Vec<&str> = all
        .iter()
        .filter(|(_, recipe)| recipe.opens_with_admission)
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        opening, ADMITTED,
        "exactly the admitted recipes open with {ADMISSION_TEXT}"
    );
    for name in ADMITTED {
        assert!(
            all[name].deps.is_empty(),
            "`{name}` opens with the admission, so no dependency may run before it"
        );
    }

    // The scan: an admitted recipe that opens with the admission is covered.
    let admitted = "test-macos *args:\n    #!/usr/bin/env bash\n    set -euo pipefail\n    \
                    {{ BUILD_HOST_ADMIT }}\n    cargo nextest list --locked\n";
    assert_eq!(uncovered(admitted), Vec::<String>::new());
    // RED — another recipe that opens with the admission is not admitted.
    assert_eq!(
        uncovered(&admitted.replace("test-macos *args:", "probe *args:")),
        ["probe"]
    );
    // RED — a command runs before the admission.
    assert_eq!(
        uncovered(&admitted.replace(
            "    {{ BUILD_HOST_ADMIT }}\n    cargo nextest list --locked\n",
            "    cargo nextest list --locked\n    {{ BUILD_HOST_ADMIT }}\n"
        )),
        ["test-macos"]
    );
}

#[test]
fn install_never_meets_the_guard() {
    let justfile = read(&root().join("justfile"));
    let all = recipes(&justfile);
    let built = building(&all);
    for name in UNGUARDED {
        assert!(
            built.contains(name),
            "the scan must still see that `{name}` builds"
        );
        assert!(
            !reaches_guard(&all, name),
            "`{name}` must not name `{GUARD}`: whoever builds from source installs on any machine"
        );
    }

    // Run for real on an opted-in MacBook: it compiles and does not refuse.
    let bench = Bench::new("bhinstall");
    bench.record(&["cargo"]);
    bench.pmset(MACBOOK, 0);
    bench.opt_in();
    // A supported platform and a version to read, so the recipe reaches cargo
    // on any host that runs this test.
    put_executable(
        &bench.bin.join("uname"),
        "#!/bin/sh\ncase \"$1\" in -s) echo Darwin ;; -m) echo arm64 ;; *) exit 64 ;; esac\n",
    );
    std::fs::write(
        bench.work.join("Cargo.toml"),
        "[package]\nname = \"ae\"\nversion = \"0.0.0\"\n",
    )
    .unwrap_or_else(|why| panic!("the fixture Cargo.toml: {why}"));
    let ran = bench.just(&["install"], SYSTEM, None);
    assert!(
        !ran.err.contains(REFUSAL) && !ran.out.contains(REFUSAL),
        "`install` must not refuse on an opted-in MacBook: {} {}",
        ran.err,
        ran.out
    );
    assert_eq!(
        bench.calls().lines().next(),
        Some("cargo build --release --locked"),
        "`install` must compile: {}",
        ran.err
    );
}

#[test]
fn the_build_scan_sees_each_way_a_recipe_can_build() {
    let good = "FUZZ := \"nightly\"\n\
                LIST := '''\n    cargo nextest list --locked\n'''\n\
                JOINED := LIST + \"\\n\" + '''\n    echo joined\n'''\n\
                test: rust-check\n\
                rust-check: _build-host rust-fmt-check rust-lint\n\
                rust-lint: _build-host\n    detached nice -n 10 cargo clippy --locked\n\
                rust-fmt-check:\n    cargo fmt --all --check\n\
                run:\n    exec just _lane test\n\
                _lane lane *args: _build-host\n    cargo nextest run --locked\n\
                list: _build-host\n    {{ LIST }}\n\
                fuzz target: _build-host _preflight\n    cargo +{{ FUZZ }} fuzz run \"$1\"\n\
                _preflight:\n    cargo fuzz --version\n    cargo +{{ FUZZ }} metadata --locked\n\
                linux: (_gate \"a b\" \"off\")\n\
                _gate flavor bus: _build-host\n    docker run x bash -c 'set -e\n    just test'\n\
                setup:\n    ensure cargo-mutants 'cargo mutants --version'\n    \
                cargo install --locked taplo-cli\n    echo \"ready — run: just test\"\n    \
                printf 'absent; just test cannot run\\n'\n\
                ship:\n    #!/usr/bin/env bash\n    set -euo pipefail\n    \
                {{ BUILD_HOST }}\n    cargo test --doc --locked\n";
    let all = recipes(good);
    assert_eq!(
        building(&all).into_iter().collect::<Vec<_>>(),
        [
            "_gate",
            "_lane",
            "fuzz",
            "linux",
            "list",
            "run",
            "rust-check",
            "rust-lint",
            "ship",
            "test"
        ],
        "the format check, the preflight probes and a quoted `just` build nothing"
    );
    assert_eq!(uncovered(good), Vec::<String>::new());
    assert!(reaches_guard(&all, "run") && !reaches_guard(&all, "setup"));
    assert!(reaches_guard(&all, "ship"), "the guard's text counts");

    // RED — one recipe without the guard, and everything that leans on it first.
    assert_eq!(
        uncovered(&good.replace("rust-lint: _build-host\n", "rust-lint:\n")),
        ["rust-lint"]
    );
    assert_eq!(
        uncovered(&good.replace("_lane lane *args: _build-host\n", "_lane lane *args:\n")),
        ["_lane", "run"]
    );
    // RED — the guard is there but runs second: the format check ran cargo first.
    assert_eq!(
        uncovered(&good.replace(
            "rust-check: _build-host rust-fmt-check",
            "rust-check: rust-fmt-check _build-host"
        )),
        ["rust-check", "test"]
    );
    assert_eq!(
        uncovered(&good.replace(": _build-host _preflight", ": _preflight _build-host")),
        ["fuzz"]
    );
    // RED — a delegator that calls cargo itself before the guarded recipe.
    assert_eq!(
        uncovered(&good.replace(
            "    exec just _lane test\n",
            "    cargo fmt\n    exec just _lane test\n"
        )),
        ["run"]
    );
    // RED — the guard's text is gone from a body, or a command precedes it.
    let opened = "    {{ BUILD_HOST }}\n    cargo test --doc --locked\n";
    for body in [
        "    cargo test --doc --locked\n",
        "    cargo test --doc --locked\n    {{ BUILD_HOST }}\n",
        "    cargo metadata --locked\n    {{ BUILD_HOST }}\n    cargo test --doc\n",
    ] {
        assert_eq!(uncovered(&good.replace(opened, body)), ["ship"], "{body}");
    }
    // RED — each spelling of a new recipe that builds.
    for body in [
        "cargo build --release --locked",
        "cargo run --locked --example affected",
        "cargo test --doc",
        "cargo +{{ FUZZ }} fuzz build",
        "cargo llvm-cov nextest",
        "cargo mutants --jobs 1",
        "cargo install --path .",
        "{{ LIST }}",
        "{{ JOINED }}",
        "bacon clippy-all",
        "just run",
    ] {
        assert_eq!(
            uncovered(&format!("{good}probe:\n    cargo fmt\n    {body}\n")),
            ["probe"],
            "{body}"
        );
    }
}

// ── The behaviour ────────────────────────────────────────────────────

/// A scratch copy of the real justfile with a `bin` directory that holds the
/// linked `just`.
struct Bench {
    base: OwnedScratch,
    work: PathBuf,
    bin: PathBuf,
}

/// `(exit code, stdout, stderr)`; a signal is -1.
struct Ran {
    code: i32,
    out: String,
    err: String,
}

/// The first `name` on the PATH this test runs with.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

fn put_executable(path: &Path, body: &str) {
    std::fs::write(path, body)
        .and_then(|()| std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)))
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

impl Bench {
    fn new(tag: &str) -> Self {
        let base = OwnedScratch::root("gate", tag);
        let (work, bin) = (base.join("work"), base.join("bin"));
        for dir in [&work, &bin] {
            std::fs::create_dir_all(dir).unwrap_or_else(|why| panic!("{}: {why}", dir.display()));
        }
        std::fs::write(work.join("justfile"), read(&root().join("justfile")))
            .unwrap_or_else(|why| panic!("the fixture justfile: {why}"));
        let Some(just) = on_path("just") else {
            panic!("just must be on PATH");
        };
        symlink(just, bin.join("just")).unwrap_or_else(|why| panic!("the linked just: {why}"));
        let bench = Self { base, work, bin };
        bench.git(None);
        bench
    }

    /// No real git. These tests run real recipe bodies when a guard is
    /// missing, and `release` must then reach no repository, not even one that
    /// encloses the scratch root. It records nothing: the justfile's own
    /// variables ask git on every `just` call. With `Some(common)` it answers
    /// `rev-parse --git-common-dir`, and only that, with `common`, as git does
    /// at the top of a main checkout; every other call fails as outside any
    /// repository.
    fn git(&self, common: Option<&str>) {
        let answer = common.map_or_else(String::new, |dir| {
            format!("[ \"$*\" = 'rev-parse --git-common-dir' ] && {{ printf '%s\\n' '{dir}'; exit 0; }}\n")
        });
        put_executable(
            &self.bin.join("git"),
            &format!("#!/bin/sh\n{answer}exit 128\n"),
        );
    }

    /// This machine opts in: the scratch checkout gets a `.git` and the marker
    /// file, and `git` names that `.git`. The marker's physical path, as the
    /// refusal names it.
    fn opt_in(&self) -> PathBuf {
        for dir in [self.work.join(".git"), self.work.join(".local")] {
            std::fs::create_dir_all(&dir).unwrap_or_else(|why| panic!("{}: {why}", dir.display()));
        }
        let marker = self.work.join(MARKER);
        std::fs::write(&marker, "").unwrap_or_else(|why| panic!("the marker: {why}"));
        self.git(Some(".git"));
        self.work
            .canonicalize()
            .unwrap_or_else(|why| panic!("the scratch checkout: {why}"))
            .join(MARKER)
    }

    /// Stubs for `tools` that only record their call. `list-sessions` fails
    /// so that no cleanup waits for a server.
    fn record(&self, tools: &[&str]) {
        for tool in tools {
            put_executable(
                &self.bin.join(tool),
                &format!(
                    "#!/bin/sh\necho \"{tool} $*\" >>\"$CALLS\"\n\
                     case \"$*\" in *list-sessions*) exit 1 ;; esac\nexit 0\n"
                ),
            );
        }
    }

    /// What the stubs recorded since the last look. The record starts empty
    /// again.
    fn calls(&self) -> String {
        let record = self.base.join("calls");
        let calls = std::fs::read_to_string(&record).unwrap_or_default();
        let _ = std::fs::remove_file(record);
        calls
    }

    /// A `pmset` that answers `-g batt`, and only that, with `text` and `status`.
    fn pmset(&self, text: &str, status: i32) {
        put_executable(
            &self.bin.join("pmset"),
            &format!(
                "#!/bin/sh\n[ \"$*\" = '-g batt' ] || exit 64\n\
                 cat <<'BATT'\n{text}\nBATT\nexit {status}\n"
            ),
        );
    }

    /// `just <words>` in the scratch checkout with nothing inherited. `system`
    /// is the PATH after `bin`.
    fn just(&self, words: &[&str], system: &str, human: Option<&str>) -> Ran {
        self.just_in(&self.work, words, system, human)
    }

    /// [`Bench::just`] in `cwd`.
    fn just_in(&self, cwd: &Path, words: &[&str], system: &str, human: Option<&str>) -> Ran {
        let human: Vec<(&str, &str)> = human
            .map(|value| ("AE_ALLOW_MACBOOK_BUILD", value))
            .into_iter()
            .collect();
        self.just_env(cwd, words, system, &human)
    }

    /// [`Bench::just_in`] with `env` as the only variables beyond the bench's own.
    fn just_env(&self, cwd: &Path, words: &[&str], system: &str, env: &[(&str, &str)]) -> Ran {
        let mut run = Invocation::new("just")
            .env_cleared()
            .env("PATH", format!("{}:{system}", self.bin.display()))
            .env("HOME", &*self.base)
            .env("TMPDIR", &*self.base)
            .env("TMUX_TMPDIR", &*self.base)
            .env("AE_TEST_TMPDIR", &*self.base)
            .env("AE_WEB_SMOKE_CHROME", self.bin.join("chrome"))
            .env("CALLS", self.base.join("calls"));
        for (key, value) in env {
            run = run.env(key, value);
        }
        for word in words {
            run = run.arg(word);
        }
        let (out, err) = (self.base.join("out"), self.base.join("err"));
        let ran =
            raw::run(&run, cwd, &out, &err).unwrap_or_else(|why| panic!("just {words:?}: {why}"));
        Ran {
            code: match ran.outcome() {
                ExitOutcome::Code(code) => code,
                ExitOutcome::Signalled => -1,
            },
            out: read(&out),
            err: read(&err),
        }
    }
}

const SYSTEM: &str = "/usr/bin:/bin";

/// Whether `ran` is the guard's refusal: exit 1 and nothing but its one line.
fn refused(ran: &Ran) -> bool {
    ran.code == 1
        && ran.out.is_empty()
        && ran.err.lines().count() == 1
        && ran.err.starts_with(REFUSAL)
}

#[test]
fn the_guard_refuses_an_opted_in_mac_with_an_internal_battery_and_nothing_else() {
    let bench = Bench::new("bhdetect");
    bench.record(&["cargo"]);
    let marker = bench.opt_in().display().to_string();

    bench.pmset(MACBOOK, 0);
    for recipe in [GUARD, "rust-build-release"] {
        let ran = bench.just(&[recipe], SYSTEM, None);
        assert!(
            refused(&ran),
            "{recipe}: an opted-in MacBook is refused: {} {}",
            ran.code,
            ran.err
        );
        for word in [
            "the hp or m2",
            "AE_ALLOW_MACBOOK_BUILD=1",
            "human",
            marker.as_str(),
            OPT_IN,
        ] {
            assert!(
                ran.err.contains(word),
                "{recipe}: the line must say {word:?}: {}",
                ran.err
            );
        }
        assert_eq!(bench.calls(), "", "{recipe} refuses before cargo");
    }
    // An exported CDPATH neither garbles nor redirects the main checkout: with
    // `.` or a decoy checkout on it, the refusal still names this checkout's
    // marker, in one line. The decoy opted in too, so a redirect would refuse
    // with the wrong file.
    let decoy = bench.base.join("decoy");
    for dir in [decoy.join(".git"), decoy.join(".local")] {
        std::fs::create_dir_all(&dir).unwrap_or_else(|why| panic!("{}: {why}", dir.display()));
    }
    std::fs::write(decoy.join(MARKER), "").unwrap_or_else(|why| panic!("the decoy: {why}"));
    let decoy = decoy.display().to_string();
    for cdpath in [".", decoy.as_str()] {
        let ran = bench.just_env(&bench.work, &[GUARD], SYSTEM, &[("CDPATH", cdpath)]);
        assert!(
            refused(&ran) && ran.err.contains(&marker),
            "CDPATH={cdpath}: the refusal must name {marker}: {} {:?} {:?}",
            ran.code,
            ran.out,
            ran.err
        );
    }
    // The override is the exact value 1 and nothing near it.
    for value in ["", "0", "true", "yes", "11"] {
        let ran = bench.just(&[GUARD], SYSTEM, Some(value));
        assert!(refused(&ran), "{value:?} does not override: {}", ran.err);
    }
    let ran = bench.just(&[GUARD], SYSTEM, Some("1"));
    assert_eq!(
        (ran.code, ran.out.as_str(), ran.err.as_str()),
        (0, "", ""),
        "the human override passes silently"
    );

    // ANY DOUBT DOES NOT REFUSE, with the marker in place.
    for (what, text, status) in [
        ("m2, a Mac mini", MAC_MINI, 0),
        (
            "a Mac mini on a UPS",
            "Now drawing from 'UPS Power'\n -Back-UPS ES 700 (id=5)\t100%; charged; present: true",
            0,
        ),
        ("an empty answer", "", 0),
        (
            "an unreadable answer",
            "pmset: unable to read the power sources",
            0,
        ),
        ("a failed pmset", MACBOOK, 1),
    ] {
        bench.pmset(text, status);
        let ran = bench.just(&[GUARD], SYSTEM, None);
        assert_eq!(
            (ran.code, ran.out.as_str(), ran.err.as_str()),
            (0, "", ""),
            "{what} must not refuse"
        );
    }
    // No pmset at all, as on the hp and CI: `/bin` holds none.
    std::fs::remove_file(bench.bin.join("pmset"))
        .unwrap_or_else(|why| panic!("the pmset stub: {why}"));
    let ran = bench.just(&[GUARD], "/bin", None);
    assert_eq!(
        (ran.code, ran.err.as_str()),
        (0, ""),
        "a host without pmset must not refuse"
    );
}

#[test]
fn a_macbook_without_the_marker_builds() {
    let bench = Bench::new("bhoptout");
    bench.record(&["cargo"]);
    bench.pmset(MACBOOK, 0);
    let marker = bench.opt_in();
    std::fs::remove_file(&marker).unwrap_or_else(|why| panic!("the marker: {why}"));

    // A public checkout: the MacBook builds, and the guard says nothing.
    let ran = bench.just(&[GUARD], SYSTEM, None);
    assert_eq!(
        (ran.code, ran.out.as_str(), ran.err.as_str()),
        (0, "", ""),
        "no marker, no refusal"
    );
    let ran = bench.just(&["rust-build-release"], SYSTEM, None);
    assert!(
        !ran.err.contains(REFUSAL),
        "no marker, no refusal: {}",
        ran.err
    );
    assert_eq!(
        bench.calls(),
        "cargo build --release --locked\n",
        "{}",
        ran.err
    );

    // ANY DOUBT DOES NOT REFUSE: the marker is in place, but no repository
    // names the main checkout.
    std::fs::write(&marker, "").unwrap_or_else(|why| panic!("the marker: {why}"));
    bench.git(None);
    let ran = bench.just(&[GUARD], SYSTEM, None);
    assert_eq!(
        (ran.code, ran.out.as_str(), ran.err.as_str()),
        (0, "", ""),
        "outside a repository the marker cannot be found and nothing refuses"
    );

    // An unreadable marker is a doubt too. A user who reads every file anyway
    // (root) cannot show it, so the arm runs only where the file is unreadable.
    bench.git(Some(".git"));
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o000))
        .unwrap_or_else(|why| panic!("the marker: {why}"));
    if std::fs::File::open(&marker).is_err() {
        let ran = bench.just(&[GUARD], SYSTEM, None);
        assert_eq!(
            (ran.code, ran.out.as_str(), ran.err.as_str()),
            (0, "", ""),
            "an unreadable marker must not refuse"
        );
    }
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o644))
        .unwrap_or_else(|why| panic!("the marker: {why}"));
    let ran = bench.just(&[GUARD], SYSTEM, None);
    assert!(
        refused(&ran),
        "the readable marker refuses again: {} {}",
        ran.code,
        ran.err
    );
}

#[test]
fn a_linked_worktree_meets_the_marker_of_its_main_checkout() {
    // Real git, so that git itself resolves the main checkout.
    let (_scratch, main, linked) = super::lane_lock_checkouts("buildhost");
    let bench = Bench::new("bhlinked");
    bench.pmset(MACBOOK, 0);
    std::fs::remove_file(bench.bin.join("git")).unwrap_or_else(|why| panic!("the git stub: {why}"));
    let Some(git) = on_path("git") else {
        panic!("git must be on PATH");
    };
    let Some(git_dir) = git.parent() else {
        panic!("{} has no directory", git.display());
    };
    let system = format!("{}:{SYSTEM}", git_dir.display());
    let put_marker = |checkout: &Path| {
        let marker = checkout.join(MARKER);
        std::fs::create_dir_all(checkout.join(".local"))
            .and_then(|()| std::fs::write(&marker, ""))
            .unwrap_or_else(|why| panic!("{}: {why}", marker.display()));
        marker
    };

    let marker = put_marker(&main);
    let named = main
        .canonicalize()
        .unwrap_or_else(|why| panic!("the main checkout: {why}"))
        .join(MARKER);
    for checkout in [&linked, &main] {
        let ran = bench.just_in(checkout, &[GUARD], &system, None);
        assert!(
            refused(&ran),
            "{}: the main checkout's marker refuses: {} {}",
            checkout.display(),
            ran.code,
            ran.err
        );
        assert!(
            ran.err.contains(&named.display().to_string()),
            "{}: the line must name {}: {}",
            checkout.display(),
            named.display(),
            ran.err
        );
    }

    // Only the main checkout's marker counts: one in the linked worktree alone
    // refuses nowhere.
    std::fs::remove_file(&marker).unwrap_or_else(|why| panic!("the marker: {why}"));
    put_marker(&linked);
    for checkout in [&linked, &main] {
        let ran = bench.just_in(checkout, &[GUARD], &system, None);
        assert_eq!(
            (ran.code, ran.out.as_str(), ran.err.as_str()),
            (0, "", ""),
            "{}: a linked worktree's own marker does not opt in",
            checkout.display()
        );
    }
}

#[test]
fn every_recipe_that_builds_refuses_before_it_drives_any_tool() {
    let bench = Bench::new("bhrecipes");
    bench.record(&DRIVEN);
    bench.pmset(MACBOOK, 0);
    bench.opt_in();
    let justfile = read(&bench.work.join("justfile"));
    let mut open = Vec::new();
    for name in building(&recipes(&justfile)) {
        if UNGUARDED.contains(&name.as_str()) {
            continue;
        }
        let mut words = vec![name.as_str()];
        if let Some((_, arguments)) = ARGUMENTS.iter().find(|(recipe, _)| *recipe == name) {
            words.extend_from_slice(arguments);
        }
        let ran = bench.just(&words, SYSTEM, None);
        // A recipe that delegates may add `just`'s own lines after the refusal,
        // and one that pipes its delegate to a log shows the refusal on stdout.
        let mut said = ran.err.lines().chain(ran.out.lines());
        if ran.code == 0 || !said.any(|line| line.starts_with(REFUSAL)) {
            open.push(format!(
                "{name}: exit {} {:?} {:?}",
                ran.code, ran.err, ran.out
            ));
        }
        let ran_tools = bench.calls();
        if !ran_tools.is_empty() {
            open.push(format!(
                "{name} drove a tool before it refused: {ran_tools:?}"
            ));
        }
    }
    assert!(open.is_empty(), "{open:#?}");

    // The stubs do record: on the opted-in machine the same recipe builds for
    // the human override and on a Mac mini.
    for (battery, human) in [(MACBOOK, Some("1")), (MAC_MINI, None)] {
        bench.pmset(battery, 0);
        let ran = bench.just(&["rust-build-release"], SYSTEM, human);
        assert!(
            !ran.err.contains(REFUSAL),
            "no refusal here ({human:?}): {}",
            ran.err
        );
        assert_eq!(
            bench.calls(),
            "cargo build --release --locked\n",
            "{}",
            ran.err
        );
    }
}
