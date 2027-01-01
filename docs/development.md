# Development

ae ships an immutable versioned Rust core, with `~/.local/bin/ae` pointing directly to it.
The repo contains that product, its installer and release lanes, the Rust test suite,
and this docs site.

## Layout

```
justfile            — dev/release pipeline (just check, just test, just release)
cliff.toml          — git-cliff config (CalVer-compatible changelog)
tests/it/           — the single Rust integration target; `doors.rs`, `gate.rs` and
                      `parity.rs` are about the repository rather than the product
tests/fixtures/     — frozen inputs the suites read (session shapes, list goldens)
install             — the bootstrap (download, verify, extract, `ae-core _install`); the
                      product's only bash file, 83 lines
Cargo.toml          — Rust package (bin + lib, both `ae`)
src/                — Rust core sources
README.md           — user-facing intro
AGENTS.md           — project-level rules for agents working in this repo
CLAUDE.md           — symlink to AGENTS.md for Claude Code
docs/               — this site; `docs/reference/contract.md` holds the
                      detail AGENTS.md indexes (module map, helpers, tool notes, doors,
                      invariants, config)
mkdocs.yml          — docs site config (read by Zensical and by Material for MkDocs)
overrides/          — the start page of the site and its repository link
```

## Toolchain

| Tool | Purpose |
|---|---|
| [just](https://github.com/casey/just) | task runner |
| [rustup](https://rustup.rs/) | pinned Rust toolchain bootstrap |
| cargo / rustfmt / clippy | Rust build, format, and lint tooling (provisioned by `just rust-setup`) |
| [shellcheck](https://github.com/koalaman/shellcheck) | bash linter, pinned to **0.11.0** and enforced by `just lint` |
| [shfmt](https://github.com/mvdan/sh) | bash formatter (indent=4, case-indent) |
| [git-cliff](https://github.com/orhun/git-cliff) | changelog from plain subjects on the first-parent chain — a merged slice contributes its merge subject |
| [gh](https://cli.github.com/) | GitHub CLI — a hard prerequisite of `just release`, which attaches the assets itself |
| [x86_64-unknown-linux-musl-gcc](https://github.com/messense/macos-cross-toolchains) | musl cross toolchain — needed by `just bundles` only. `brew install messense/macos-cross-toolchains/x86_64-unknown-linux-musl` |
| [mkdocs-material](https://squidfunk.github.io/mkdocs-material/) | docs site (optional, only for `just docs` and `just docs-build`) |
| [zensical](https://zensical.org/) | the public site, pinned to **0.1.8**: `zensical build --clean --strict` writes `./site` |

### Publish the site

1. Run `zensical build --clean --strict`.
2. Draw each `<pre class="mermaid">` block in `site/` once with Mermaid 12.4.1, and replace the block with that SVG.
   The sources in `docs/` stay Mermaid, because GitHub draws them. With a block left, that page loads Mermaid from another server.
   Put each SVG in this frame. `W` is three quarters of the `viewBox` width, rounded up: the 16px letters are then never below 12px.
   `<div class="mermaid" style="--w:Wpx"><p class="hint" aria-hidden="true">Scroll sideways to see the whole diagram →</p><div class="scroll" tabindex="0" role="group" aria-label="Diagram, scrolls sideways when it is wider than the page">SVG</div></div>`
3. Remove `site/assets/images/favicon.png`. No page uses it. `site/` must hold no binary file and no file above 2 MiB.
4. When the Zensical version changes, update `docs/assets/site-licences.txt`: the versions and the licence texts. The list in
   `site/assets/javascripts/LICENSE` is not complete. Find the version of `zensical-ui` that Zensical installs and read two places at
   that tag of https://github.com/zensical/ui: `package.json` with `package-lock.json`, build packages too, and the ready-built
   search client `src/assets/javascripts/components/search/client/index.js`, whose packages stand in no list.
   The footer of each page links `site-licences.txt`.
5. Add an empty `site/.nojekyll` and commit the content of `site/` to the branch `gh-pages`.

### Pinned versions

AGENTS.md carries the rule: pins, not channels, and the files below are the single sources. This is the full list with its versions; where it and a source disagree, the source wins.

| What | Pin | Declared in |
|---|---|---|
| Compiler | `1.97.1` (exact release) | `rust-toolchain.toml` |
| Edition / MSRV | `2024` / `rust-version = "1.97.1"` | `Cargo.toml` |
| Profile + components | `minimal` + rustfmt, clippy, llvm-tools | `rust-toolchain.toml` |
| Targets | `aarch64-apple-darwin`, `x86_64-unknown-linux-musl` | `rust-toolchain.toml`, justfile, `deny.toml` |
| Dev tools | nextest `0.9.151`, taplo `0.10.0`, deny `0.20.2`, mutants `27.1.0`, llvm-cov `0.9.0`, vet `0.10.2`, git-cliff `2.13.1`; cargo-fuzz `0.13.2` on request, not by `rust-setup` | justfile `*_VERSION` — the single source |
| Fuzz compiler | `nightly-2026-08-20` (exact). The product compiler does not move; there is no `fuzz/rust-toolchain.toml`, the lane passes `cargo +<pin>` | justfile `FUZZ_TOOLCHAIN` — the only source |
| `just` | `1.57.0` | justfile `JUST_VERSION`, which `just release` checks |
| tmux floor | `3.4` — a launch and the picker REFUSE below it; `list`/`version`/`doctor`/`upgrade` do not. Ubuntu 24.04 and Homebrew both package a tmux that clears it | `src/l1_platform/tmux_floor.rs` |

## Common commands

**What the bash lint lane does and does not cover.** `just lint` pins shellcheck to 0.11.0
and refuses to run against any other version — the finding set moves between releases, so an
unpinned linter is a gate that changes without a commit. It then enforces a severity floor of
`warning`: warnings and errors fail the lane, and everything below warning — informational
and style diagnostics alike — does not. A green `just
lint` therefore does **not** mean plain `shellcheck` reports nothing. It currently leaves 93
info-level notes standing — 55 SC2031 and 38 SC2030, all in the suites, where the subshells
are deliberate isolation and restructuring them would trade real test safety for a clean
linter page. The SC2016 and SC2329 sites carry their own reasoned comments instead.

```bash
just check            # shellcheck + shfmt (diff mode)
just format           # shfmt -w
just test             # compile every fuzz target + unit + integration
just test             # the whole test surface (= just rust-check)
just pre              # ADVISORY: fmt + clippy + unit + guard tests, NOT the gate
just lane-lock status # the gate lane lock: claim <name> [secs] | release <name> | cancel-wait <name> | status
just check            # shellcheck + shfmt over install, the one bash file
just install          # checkout-mode immutable versioned install
just rust-setup       # install pinned Rust toolchain and dev tools
just rust-check       # Rust fmt, clippy, compile every fuzz target, nextest, doctests
just rust-prune       # report stale ae build output here; apply=yes cleans it
just rust-stress 'test(=menu::x)' 20 600  # one named filter, repeated, bounded (see Stress runs)
just version          # current AE_VERSION
just bundles          # both platform bundles + release SHA256SUMS into ./dist
just test-macos       # the Mac boundary subset (.config/macos-subset); print=yes prints it, runs nothing
just release-proof    # the hp's whole green receipt (or its merge gate on a whole-green base) over ssh, plus a Mac receipt or just test-macos
just release          # check → release-proof → rust-deny → CalVer → bundles → smoke → tag → gh release
just docs             # serve the docs site locally on http://localhost:8000
just docs-build       # build the static site into ./site
```

**The gate on real Linux, locally.** `just rust-linux` runs `just rust-setup` and
`just test` inside a local Linux container, natively arm64. The checkout is bound
read-only, the CARGO_HOME/RUSTUP_HOME/CARGO_TARGET_DIR caches live in named
volumes (`ae-linux-arm64-*`; remove them by name for a cold run), the container
runs non-root as the invoking uid, and everything it creates carries the
`ae.lane=linux` label. The base image and the two host-fetched binaries are
digest-pinned in the justfile. The target volume is shared by every checkout, so
the container rebuilds the `ae` package from the mounted tree
(`cargo clean --locked -p ae`) before the gate runs — without it, one checkout
could test another's build (#190). Before anything runs, the container compares
the mounted checkout with what the host recorded — HEAD, tree id and the count of
dirty paths — and stops with exit 3 on a mismatch, so a lane run is evidence for
the tree it names. For a dirty tree that identity is HEAD plus the count only,
never the content, so exact evidence needs a clean checkout. `just rust-linux-smoke` executes the x86_64 musl
bundle from `./dist` in an amd64 container — the run proof `just bundles` cannot
make on an arm64 macOS host, where its byte search is the degraded form. (An amd64 GATE
was tried and dropped: under QEMU user emulation `rust-setup` cannot build
cargo-nextest, whose aws-lc-sys build script segfaults.)

**Ubuntu 26.04, two arms.** `just rust-linux-26 [bus]` is the same gate on a
digest-pinned Ubuntu 26.04 image, with its own cache volumes
(`ae-linux26-arm64-*`; it never shares a cache with the 24.04 lane). The `bus`
parameter is `stall` by default, or `off` (the validated-host arm: the container as
it is, no bus set up); anything else exits 2 on the host before Docker starts.
The `stall` arm reproduces a slow host: 26.04 ships tmux 3.6, which asks the
session bus for a systemd transient scope whenever it spawns or respawns a pane
child, and where the user manager answers slowly each of those waits out that
timeout. On that arm a private `dbus-daemon` is the only session bus and the
activation of `org.freedesktop.systemd1` never completes. The stall is PROVEN
before the first build step: a method call to that name must end in a reply timeout
(`NoReply`) after at least two seconds, otherwise the run stops with exit 4, so a
green stall run cannot silently have run without it. The stall arm is the default
since it went green (#267). The 24.04 lane runs with no bus at
all. Both lanes are on demand: `just test`, `just pre` and `just release` never run
them. They are arm64 only; the x86_64 proof of Ubuntu 26.04 is a human run on
x86_64 hardware, and nothing here claims it.

## Build hosts

The development of ae does not build on the MacBook. The hp (Linux) and m2 (a Mac mini) are the
build hosts: gates, releases (`just release` on m2, which proves the hp's receipt over ssh) and
every other build run there. Releases and whole gates that ran on the MacBook filled the checkout's
`target/` until the disk was full.

**The opt-in marker.** This rule is a preference of the project's own machines, not a rule for
users. A machine opts in with the marker file `.local/build-host-refuse` in its main checkout. The
MacBook has that file. A checkout without the marker never refuses, so a user who builds from
source on a MacBook is never stopped. The guard finds the main checkout from
`git rev-parse --git-common-dir`, as the lane lock does, so a linked worktree meets the marker of
its main checkout. An exported `CDPATH` does not change that result. To opt a machine out again,
remove the file. The refusal line names the file.

`install` is the one recipe that builds and never meets the guard. With the marker, every other
recipe that compiles or runs the workspace with cargo, directly or through another recipe,
refuses on the MacBook before any cargo call. The refusal is one line that names the marker
file, the hosts and the override. The recipes are `test`, `rust-check`,
`test-affected`, `test-macos`, `pre`, `guards`, `release`, `release-proof`, `bundles`, the `rust-*`
build, test, lint, fuzz, stress, coverage and mutation lanes, `harness-smoke`, `web-smoke`, `catalog-refresh`,
`rust-linux` and `rust-linux-26` (their container builds on the same disk) and `rust-watch`. The
one shared guard is the justfile text `BUILD_HOST`. The private recipe `_build-host` runs it, and
`release` opens with it as its first command, because release specs read that header line exactly.
`tests/it/gate/build_host.rs` derives the set from the justfile and pins that each member meets the
guard before it can build.

**What the owner admits on the MacBook (D57).** Three recipes open with the justfile text
`BUILD_HOST_ADMIT` instead of naming `_build-host`: `test-macos`, `_tmux-isolated` and
`release-proof`. That text defines the guard from `BUILD_HOST` itself and runs it once. Where the
guard would refuse, each of the three admits only this and refuses everything else with the
guard's own line:

1. `test-macos`, also with `print=yes`, runs only the Mac subset that HEAD commits. The working
   `.config/macos-subset` must hold the committed bytes. `print=yes` prints the filterset and
   skips `cargo nextest list`, which compiles outside the sized lane.
2. `_tmux-isolated` admits lane `test` with exactly `-E` and the filterset of that committed
   subset, compared by content. Any other lane, filter or argument refuses.
3. `release-proof` admits only `cluster=` and `cluster-check=` ([Release proof](#release-proof)),
   and only for a caller that holds the lane claim named in `AE_LANE_CLAIM`. The verifier build
   runs at `nice -n 10`, sized by `jobs-budget`.

The build-host census pins the three names and that the admission is the guard's own text.

`install` builds one release binary, so whoever builds ae from source installs it on any
machine. What compiles nothing of the workspace stays allowed too: the bash lane (`just check`), `rust-fmt`, `rust-fmt-check`,
`lane-lock`, `rust-prune`, `rust-deny`, `rust-vet` and `rust-setup`.

**How the MacBook is told apart.** It is a Mac with an internal battery: `pmset -g batt` names
`InternalBattery` there. A Mac mini answers with the power source line only, and nothing but
`InternalBattery` matches, so a UPS does not refuse either. Linux has no `pmset`. `sysctl hw.model` does not say which Mac is a laptop
(the MacBook answers `Mac17,9`, m2 `Mac14,12`). Any doubt does not refuse: no repository, no
marker file or an unreadable one, no `pmset`, a failed one or any other answer lets the recipe
run, so the hp, m2 and CI never break. The guard stops a habit, not an attack: a `cargo` typed by
hand is not stopped.

**The human override.** `AE_ALLOW_MACBOOK_BUILD=1`, that exact value, lets a recipe build on the
MacBook. It is the human's call, and agents never set it. A test fixture that clears its
environment drops the override. Such a fixture meets the refusal only when its own directory
resolves to an opted-in main checkout, so a whole `just test` on the MacBook can still meet it.

## Lane reference

Every `just` recipe of the Rust lanes and what it is. AGENTS.md carries the short form of the rows that hold a rule (the gate, `just pre`, the lane lock, mutants, fuzz, deny/vet, prune, the on-demand lanes); every row is here in full.

| Recipe | What it is |
|---|---|
| `just rust-setup` | bootstrap: toolchain + pinned tools. Idempotent |
| `just test` / `just rust-check` | **the whole gate**: `rust-fmt-check` + `rust-lint` + `rust-fuzz-check` + `rust-test`. The hp runs it for a release, unless the hp's merge gate on a whole-green base proves the tree ([Release proof](#release-proof)). One to three plain failures are repeated at once ([Repeats](#repeats-of-failed-tests)) |
| `just test-affected [base=<ref>] [print=yes]` | **the merge gate** (M1, one hop): `rust-fmt-check` + `rust-lint` + `rust-fuzz-check`, then every unit test, the `doors`, `floor` and `gate` guard modules and the integration modules the change reaches, through the lane's filtered arm, plus the doctests when a `src/` file changed and `just check` when `install` changed. The whole lane when the selector cannot place the change. A clean committed tree that does not move; a green run writes the merge-gate receipt `merge-<tree hash>`, never the whole receipt. `print=yes` measures the working tree and prints the selection. It runs no test but may compile the selector, so run it inside a lane claim or at low load (see [The merge gate](#the-merge-gate)) |
| `just pre` | **ADVISORY, NOT the gate**, never cited as it: `rust-fmt-check` + `rust-lint` + the unit tests + the guard tests of `just guards`, through the lane's filtered arm. No doctests, no fuzz compile, no retries; `just test` stays exact |
| `just guards` | **ADVISORY, NOT the gate**, never cited as it: `rust-fmt-check` + the `doors`, `floor` and `gate` guard modules of `tests/it` + the whole-tree source censuses outside them (`GUARD_TESTS`: every `tests/it` test that reads a tree of source files or a seed corpus, which `every_census_test_runs_in_just_guards` derives from the source and fails for one missing from the list; the unit census `sc_147_every_watchdog_action_carries_its_pinned_alert_meaning`, `src/l2_model/events.rs:2860`, runs in `just pre` only), one justfile variable (`GUARD_FILTER`) that `just pre` reads too. No unit tests, lint, doctests, fuzz compile or retries. On a shared host it takes a lane claim like any multi-file filter |
| `just lane-lock claim <name> [secs]` / `release <name>` / `cancel-wait <name>` / `status` | the gate lane lock, one gate per machine: the MAIN checkout's `.local/locks/gate` directory (resolved from a linked worktree), whose `owner` line the recipe creates EXCLUSIVELY: that create is the claim, because `mkdir` is not atomic on every host (Ubuntu 26.04's uutils reports success for a directory that exists) and there the hand protocol has no owner proof; the `next` file. Same on-disk protocol as the hand one. A claim with `secs` above 0 takes a ticket in `.local/locks/queue/` and claims first come, first served across every worktree and session; a `next` written outside the queue still outranks it, and `status` lists the queue (see The lane lock). A won claim prints `bind runs to this claim: export AE_LANE_CLAIM=<name>`. `release` refuses any other owner; it never steals or clears a stale lock, it reports one (`status` exit 1 while held). `claim` refuses, taking no lock, when a volume it is about to fill has less than `AE_LANE_MIN_FREE_GIB` free (see The lane lock). `claim` and `release` print the package temperature and throttle count, and a claim cools before it takes a free gate while the package is above `AE_LANE_MAX_TEMP_C` (default 75 °C, at most 10 min; see The lane lock). `cancel-wait <name>` stops a claim that is still waiting, never a holder (see The lane lock) |
| `just check` | the bash lane: shellcheck + shfmt over `install` |
| `just rust-fmt` / `rust-fmt-check` | `cargo fmt` + `taplo fmt`, including the separate fuzz crate with the product rustfmt, without the fuzz nightly |
| `just rust-lint` | `cargo clippy --locked --all-targets --all-features -- -D warnings` + `taplo lint`, cargo at nice 10 with `CARGO_BUILD_JOBS` from the one sizing helper below |
| `just rust-test` | `cargo nextest run --locked` **and** `cargo test --doc --locked -- --test-threads <the lane's thread count>`. Both. nextest does not run doctests, and rustdoc starts one doctest per core unless told |
| `just rust-fuzz-check` | product compiler, locked `cargo check --bins` over every fuzz target; no execution. Uses inherited `CARGO_TARGET_DIR` or root `target`. Nice 10, jobs from the one sizing helper below, then capped at four |
| `just rust-deny` / `rust-vet` | supply chain. The TLS graph is EXEMPTED, not audited (docs/history.md §11) |
| `just rust-mutants` | does the suite discriminate? A product slice runs it `--in-diff` over its own diff before freeze and answers every survivor in the freeze report (test added, or named equivalent); budget bounded, LOCAL, no percentage ever cited or gated (docs/development.md §Mutation testing). Bounded in config: 2 tests, 60 s kill (three named tests 180 s, below), RSS watcher (`AE_MUTANTS_RSS_MAX_MB`, default 2048). `rust-cov` reports, never gates |
| `just rust-fuzz target=<name> secs=60` / `rust-fuzz-all secs=60` | human-run cargo-fuzz over the hostile parsers, on an exact nightly. Refuses on an unpinned tool or a stale `fuzz/Cargo.lock`, ends on the cutover evidence line, and REPORTS — CI carries no nightly and never runs it (`fuzz/README.md`) |
| `just licenses [check]` | Refresh or verify the two platform notices after dependency or vendor changes. At each Rust bump verify the musl version and its COPYRIGHT against the pinned target. |
| `just rust-build-release` / `bundles` | native release binary at `target/release/ae` (host only, a bare clone must build) / both platform bundles + `SHA256SUMS` into `dist/` from one two-target cargo build (native binary under `target/aarch64-apple-darwin/release/`; needs the musl cross toolchain) |
| `just rust-stress <filterset> [count=10] [secs=900]` | the BOUNDED repeat run: nextest `--stress-count` over ONE named filterset (a module or a test, never the suite), through the isolated lane. Refuses to start above load1 14 or when load1 cannot be read (status 1), refuses an empty or `all()` filter, a count or bound that is not a plain integer, or a host without `timeout`/`gtimeout` (status 2); threads are the lane's sizing (below), cargo runs at nice 10 under `timeout -k 5 <secs>` (status 124 when the bound ends it) and the lane reaps what it started. It judges the run's own JUnit report, not nextest's exit status alone: status 100 when any iteration failed, status 1 when one did not run or the report is missing (nextest 0.9.143 exits 0 when only the last iteration passed). Never in the gate, CI or mutants. See Stress runs |
| `just rust-prune` / `rust-prune apply=yes` | THIS checkout's stale `ae` build output: the report is the default and removes nothing, `apply=yes` runs six fixed `cargo clean -p ae` cleans, each proved by a `--dry-run` path check first. Refuses a redirected target dir, a non-root cwd, a linked tree, a process using the checkout or a dry run it cannot prove (a stdout line that is not an absolute path inside its tree, no single valid `Summary`). Own tree only, never during a gate (`docs/development.md`) |
| `just catalog-refresh [input=<file>.json]` | DEV-TIME ONLY, network: regenerate the model catalog snapshot `src/l2_model/catalog/snapshot.rs` from models.dev, staged under `.local/catalog` and replaced only after every step succeeds; `input=` regenerates from a pinned capture and its `.headers` file. Never reached by a test, gate, release or CI lane. Review the diff like code: rates feed `ae usage`, effort lists feed `ae init` |
| `just test-macos` / `test-macos print=yes` | the Mac boundary subset: every unit test, the integration tests `.config/macos-subset` names, and the `gate::macos_subset` guard. A whole green run on a steady, clean Mac checkout writes a subset receipt. `print=yes` lists the filterset and tests. A malformed manifest refuses. One to three plain failures are repeated at once ([Repeats](#repeats-of-failed-tests)). [Release proof](#release-proof) |
| `just release-proof [expect=<head>:<tree>] [hp=run] [record=<file>]` | the hp's whole green receipt for this clean HEAD over ssh, tried first, or else the hp's merge-gate receipt of this tree on a whole-green base; plus a matching Mac subset receipt or `just test-macos`. It prints one canonical `Release proof:` line and writes it to `record=<file>`. Needs `AE_RELEASE_HP` and `AE_RELEASE_HP_ROOT`. [Release proof](#release-proof) |
| `just release-prepare proof=<absolute dir>` | the release commit from two receipts in a directory, for a release whose tests ran on other machines. It compiles, pushes, tags and publishes nothing. [A release from a directory](#a-release-from-a-directory) |
| `just release-verify bundles=<absolute dir>` | checks two prebuilt bundles as data against the release commit HEAD and writes their `SHA256SUMS`. It runs, pushes and publishes nothing. [A release from a directory](#a-release-from-a-directory) |
| `just release` | the whole release, locally: check, `release-proof`, rust-deny and an identity recheck before the bump. Pre-flight refuses before any state is written, a missing hp destination included |
| `just rust-linux` / `rust-linux-26` / `rust-linux-smoke` | ON DEMAND, never reached by `just test`, `just pre` or `just release`: the gate on real Linux, native arm64, in a local container (read-only checkout, `ae-linux-arm64-*` cache volumes, non-root, the mounted source checked against the host's HEAD, tree and dirty count) / the same on Ubuntu 26.04, own `ae-linux26-arm64-*` volumes; `rust-linux-26` (bus `stall`, the default since that arm went green, #267) adds a stalling session bus proved before the build, `rust-linux-26 off` is the validated-host arm / the x86_64 musl release bundle from `./dist` executed in an amd64 container. arm64 only: the x86_64 proof of Ubuntu 26.04 is a human run on x86_64 hardware |
| `just harness-smoke [control\|slim\|slim-codex]` | ON-DEMAND live smoke of the adapter rows against the REAL harness binaries and logins (a few short turns per tool); never in the gate, CI or mutants; control = hang shim, no spend; slim = the real claude, slim-codex = the real codex, each against a stand-in of the API, no login and no spend |
| `just web-smoke [plant\|plant-walk\|plant-pick\|plant-tab]` | ON-DEMAND browser smoke of `ae web`: headless Chrome (the absolute path in `AE_WEB_SMOKE_CHROME`, else the stock install path) against a real loopback listener over a scratch state root, four cells (1440x900 and 360x740, light and dark); the real sends are in the 1440x900 dark cell (the Send click and the walk's verdicts and edge cases) and in the S3a compose cell (`s3a-*`: a decision answer and a new topic, each sent by one press, a board that changes while an answer is on its way, a lost receipt and Check again, on a second scratch listener); never in the gate, the Mac subset, CI or mutants; a normal run lists all failed stages at the end and fails if any stage failed or could not run; each plant passes only when its served-faulty `app.mjs` fails at one named check: `plant` (no focus guard) at `focus-kept`, `plant-walk` (Keep sends the Ask line) at `walk-keep`, `plant-pick` (the recommended option sends nothing) at `t1-pick-recommended` and `plant-tab` (no tab focus guard) at `tab-focus-kept`, both in the topic tab cases (`t1-*`, `tab-focus-kept`). [Browser smoke](web.md#browser-smoke) |

## Tests

**The whole test surface is Rust.** `just rust-check` is format, lint, a locked stable
`cargo check --bins` of every fuzz target, `cargo nextest` over
the unit tests and the single `tests/it` integration target, and `cargo test --doc` for the
doctests. `just test` is that same command, the whole gate, and the hp runs it for a release unless
the hp's merge gate on a whole-green base proves the tree.
A merge runs `just test-affected`, the same checks with only the tests the change reaches (see
[The merge gate](#the-merge-gate)). `just rust-mutants`
asks the harder question: whether those tests would ever go red (see Mutation testing below). The `menu` module drives a
real tmux server and real attached clients, so `.config/nextest.toml` keeps all of it in one
small test-group: parallel load can starve a client the test is waiting on, and the group
bounds that contention without weakening a single assertion.

**`just pre` is advisory, not the gate.** It runs `rust-fmt-check`, `rust-lint`, the unit tests
(library and bin) and the guard tests of `just guards` through the lane's filtered arm, so a
format, lint or guard failure shows in minutes less than the gate needs to reach it. It skips
the rest of `tests/it`, the fuzz compile and the doctests, retries nothing, and a green
`just pre` is never cited as a green gate: only `just test-affected` (the merge gate) and
`just test` (the whole gate) are.

**The census tests are guards too.** A whole-tree census is an integration test that reads a
tree of source files (the shared source view, a module family, a directory under `src/`,
`tests/` or `fuzz/`) instead of one named file, so one new or changed file anywhere turns it red: a product file that
reads `Meta` directly, or a frozen spec that rolls its own scratch root. A guard run that skips
them is green while a whole lane is red (trains 1128z and 1129b, 2026-12-01). `GUARD_TESTS` in
the justfile lists the census tests that live outside the `doors`, `floor` and `gate` modules,
and `GUARD_FILTER` selects them for `just guards` and `just pre`. The guard
`every_census_test_runs_in_just_guards` (`tests/it/gate/census_spec.rs`) derives the census tests
from the source with the selector's own source reads (`tests/it/gate/census.rs`) and fails,
naming each, for one that is in neither list, so a new census joins the guard set in the commit
that adds it. A test that reaches a census only through a helper of another file, by a `use`
import, is not seen: the whole hp run stays the backstop. A census among the unit tests of
`src/` (today `sc_147_*` in `src/l2_model/events.rs`) is outside `just guards`, which runs
`--test it`, and runs in `just pre` and the whole lane. A test that runs clippy over the
product reads no source file, so no read marks it: `COMPILER_CENSUSES` in the spec names it
(today `phase3::criterion_3_the_places_this_crate_can_read_the_world_are_the_inventoried_ones`)
and `GUARD_TESTS` lists it by hand.

**The lane lock.** One machine runs one gate at a time. `just lane-lock claim <name> [secs]`
takes the lock (waiting up to `secs`, printing the holder every 30 s), `release <name>` gives it
back, `status` names the holder and its age. The lock is the main checkout's
`.local/locks/gate` directory holding one `owner` line (`<name> <UTC timestamp>`), which the
recipe creates exclusively: that create is the claim, not the `mkdir` before it, because a
`mkdir` is not atomic on every host (Ubuntu 26.04's uutils reports success for a directory that
exists, so two claimants can both get past it). The hand-typed `mkdir` has no such proof there;
on such a host only the recipe is exclusive. Resolved from a linked worktree, so every checkout
meets the same lock, and the same protocol as the hand-typed one, so a holder on either spelling
blocks the other. A claim with `secs` above 0 queues by itself: it writes
a ticket in `.local/locks/queue/` and takes the free gate only when its ticket is the oldest live one,
first come, first served across every worktree and session of the machine. A ticket whose claim is gone
is removed by the next claim that sees it; a damaged one blocks until a human removes it. A name written
into `.local/locks/next` outside the queue (the lead, a hand waiter, an old script) lets that name
through and blocks every other one, as before; the waiting head of the queue writes its own name into an
empty `next`, and every claim that `next` names empties it on success. A `next` that holds no single
claim name (a link, more than 256 bytes, unreadable, or other text) blocks every claim until the lead
clears it. A writer outside the queue whose write to `next` lands after the queue's final recheck of
`next` (the same file, size and mtime, or still absent) and before the rename or truncate that follows
it is overwritten, which can strand a legacy waiter that relied on it (a residual the lead accepted).
`status` lists the queue in order, with each ticket's age and whether it is live, unsure or stale,
and names every damaged entry. `release` refuses any owner but `<name>`
and leaves the lock intact, and works inside the directory it checked: a release that stalls
cannot remove the lock of whoever claimed after it, however the first lock was released (this
recipe or the hand protocol), because the directory it stands in is gone. One tiny window is
named and accepted: a claim creates the `gate` directory before it writes its `owner` line, so
a release whose last identity check and final `rmdir` straddle the lock being released by
someone else and re-claimed could remove that still-empty new directory. The hand protocol
retires once the recipe is the only spelling. Nothing here steals or
clears a lock: one that looks abandoned (`status` says `suspect`) is reported, and the holder,
the lead or a human clears it by hand.

**The disk floor (`AE_LANE_MIN_FREE_GIB`).** A full disk once stopped a release after its claim
and left a suspect lock, so `just release` and `just lane-lock claim` refuse before any effect
when a volume they are about to fill is short of space: `release` before anything else (before
its claim, fetch, `gh` calls and bump), `claim` before it creates the lock directory and again
before each attempt of a waiting claim. A refusal takes no lock and says
`<recipe>: refused: <mount point> has <X.Y> GiB free, below the <N> GiB floor
(AE_LANE_MIN_FREE_GIB); checked for <path>`, exit 1. Volumes checked, each once: the checkout's
toplevel, for a claim also the shared `.local/locks` of the MAIN checkout (a linked worktree can sit
on another mount than the checkout whose `gate/owner` the claim writes), and the `target_directory`
and `build_directory` that `cargo metadata --no-deps --locked` reports, which follow
`CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR` and the `build.target-dir` and `build.build-dir`
config keys as cargo does (the lane's own `/tmp` scratch is not checked). Both directory fields are
read as the top-level keys of cargo's one JSON object, never by a text search: a field of the same
name inside a package or the `metadata` tables, which cargo prints after its own, never counts. The
pinned toolchain's cargo emits both, so a missing one refuses.
The floor is `AE_LANE_MIN_FREE_GIB` whole GiB, default 20. `0` turns the check off before any
`df` or cargo call, for the synthetic fixtures of `tests/it/gate` and for a human who accepts
the risk; an agent does not set it without a ruling. A value that is not whole GiB refuses with
exit 2. Anything the check cannot read (cargo metadata fails, a path with a backslash, a `df`
line without its numbers) refuses too. A path that does not exist yet is measured through its
nearest existing ancestor and is not created. `lane-lock release`, `status` and `cancel-wait`
never check the disk, so a full disk never stops a holder from giving its lock back.

**The thermal line and the cool-down (`AE_LANE_MAX_TEMP_C`).** The hp is a laptop that throttled for hours under
back-to-back gates, so `claim` and `release` each print one line after their result line:
`lane-lock: thermal at claim|release: package <T> C, package_throttle_count <N>`. Both values come
from read-only sysfs (the `coretemp` hwmon's `temp1_input` and cpu0's `package_throttle_count`); a
value that cannot be read, as on macOS, prints `unknown` and never changes an exit status. Before a
claim takes a free gate that the queue lets it take, it waits while the package reads above
`AE_LANE_MAX_TEMP_C` whole degrees (default 75, `0` turns the wait off, anything else but a whole
number refuses with exit 2): in steps of 30 s, at most 600 s, then one line says `claiming anyway`.
An unknown reading never waits. The wait holds no gate, happens once per claim, counts against the
`secs` budget, and stays cancellable by `cancel-wait`. A claim behind a holder or a queue name waits
for the gate first and cools after, so the reading is the box after the holder, not while the holder
heats it. `AE_LANE_COOL_STEP_SECS`, `AE_LANE_COOL_CAP_SECS` and `AE_LANE_SYSFS_ROOT` are test seams.

**Cancel a waiting claim (`just lane-lock cancel-wait <name>`).** A claim that waits is the recipe
shell itself, and stopping it by a process list or a signal needs a pid set. The recipe keeps no
such set: a waiting claim registers a private incarnation directory
`<main checkout>/.local/locks/waiting/w.XXXXXX` (`mktemp`, so no later claim can recreate that
path) with one state file, `waiting`, `acquiring` or `cancelled`, of one line
`<name> <pid> <identity> <host>`. The claim leaves `waiting` by `mv waiting acquiring` before
each attempt after the first, and `cancel-wait` leaves it by `mv waiting cancelled`: one rename
path, so exactly one of them wins. After a cancel wins, that claim can never acquire, even if the
gate is free by then; a claim that has begun to acquire can no longer be cancelled. The claim
sleeps in whole seconds and looks for `cancelled` after each, so a cancel ends it within about a
second, while the attempt and the printed `waiting` line keep their 30 s poll. Either rename moves
nothing unless its source is a plain file and its destination does not exist in any form. A claim
that cannot publish its record, or publish it again after an attempt, stops with a refusal rather
than wait where nothing can cancel it; the `waiting` directory must be a plain directory, not a
link, for the claim to register under it and for `cancel-wait` to read it. `cancel-wait` validates before it moves anything: the
incarnation holds exactly one entry, a plain state file whose whole content is exactly one well
formed line; exactly one live record names `<name>`; the gate holder is another name; its state is
`waiting`; its host is this machine's; and its pid is alive with the recorded start identity. Any
doubt refuses (exit 1) and leaves everything alone. A record whose process is provably gone, in any
state, is stale: `cancel-wait` removes it, never counts it, and exits 1 if nothing live was left to
cancel. It never signals anything. Concurrent claims of one name may coexist, since the owner line
still decides acquisition, and `cancel-wait` then refuses and moves nothing. A SIGKILLed claim
leaves such a stale directory; a record removed by hand cancels its claim at its next check.

**The gate process registry (#340).** A lane lock is released only after every process a gate
started under that claim has ended. Otherwise the lock stays held with a suspect note. Three parts
keep this true:

1. Every long step of a gate recipe that runs under a lane claim (`test`, `rust-check`,
   `test-affected`, `pre`) has one of three shapes (#342):
   - Every cargo step runs `detached` (part 2): `cargo fmt` in `rust-fmt-check`, clippy in
     `rust-lint`, the fuzz `cargo check`, the selector and the doctests of `test-affected`, and every
     cargo run of the test lane. The registry and `detached` are one shared text, the justfile's
     `DETACHED`.
   - Every other long step of a shebang recipe runs through `nest` (the justfile's `NEST`): a nested
     `just`, `taplo lint`, and the supervisor of `detached` itself.
   - A linewise line, or the last command of a recipe, runs with `exec`: `rust-test`, `_pre-test`,
     `rust-cov` and `rust-mutants` exec their nested `just`, `lint` and `format-check` exec
     shellcheck and shfmt, and `rust-fmt-check` execs `taplo fmt` last.

   `just` passes a TERM only to the recipe process it started. It does not pass on an INT or a HUP
   sent to its pid alone: it waits until the recipe ends. `nest` passes TERM on to its child and waits
   until the child is gone, so a signal to any level reaches the cargo run, and every level waits for
   the level below. After a signal, every level ends nonzero (128 + the first signal), and no later
   step starts (a stopped `just test` runs no doctests). `nest` alone does not stop a cargo step: a
   TERM to the cargo pid leaves `cargo check` and its compilers running (measured on Linux), so cargo
   needs the supervisor. A shebang bash ends on a TERM and leaves its foreground child running, on
   macOS and on Linux. Without `exec`, dash keeps the command of a linewise line as a child of
   `sh -c`, and the TERM ends only dash.

   `just release` and the recipes it runs follow the same three shapes (#345). Every nested `just`
   of `release`, `bundles` and `_cliff-run` runs through `nest`. Every cargo step of `release`,
   `bundles` and `rust-deny` runs `detached`, including the release doctests and the two-target
   release build. `bundle` runs `tar` through `nest`, the release smoke runs `ae doctor` through
   `nest`, and `_cliff-run` execs `git-cliff`. A command substitution such as `VERSION=$(just bump)`
   runs in a subshell that no trap reaches, so a long step whose output a recipe keeps runs through
   `nest_capture <var> <command...>` (in `NEST`): the step is a child of `nest`, its stdout goes to a
   temporary file under TMPDIR, and `$(<file)` reads the text back with the same newline rule as
   `$( )`. The release doctests run as a function through `nest`, which forks as the `( )` they
   replace did, so the sizing exports stay out of the bundles.

   An accepted output delta (lead ruling, #345, the same as #342): `rust-deny` is now a shebang
   recipe, so `just` no longer echoes its `cargo deny` line, and under `just --quiet` the cargo deny
   streams can show. The exit codes, the failure text of cargo deny and the release order are
   unchanged.

   The residual: a short foreground command of about one second or less (git, ps, tmux, a receipt
   probe, `shellcheck --version`) runs outside these shapes. A TERM during such a command can leave it
   running for the rest of its short life. It holds no target lock. In `just release` the residual
   also holds the network steps of the publication, bounded by the network and some seconds long:
   `git fetch`, `git pull --rebase`, `git push`, and `gh release view`, `upload`, `edit` and `create`.
   They stay in the foreground on purpose (lead ruling, #345). The release smoke's
   `ae --version` probe runs inside its `timeout 10` bound, and a TERM during `nest_capture` can leave
   its one temporary file behind.
2. `detached` starts cargo under the perl supervisor (the justfile's `REAP`). Cargo still gets a
   session of its own without a controlling terminal (#149). Before cargo can exist, the supervisor
   writes an entry to `<main checkout>/.local/locks/groups/<pid>.<identity>`. The entry holds its own
   pid and start identity and the claim the run serves: the lock's owner line, or `free` (see "Which
   claim a run serves" below). Only an owner file that does not exist means a free lane: one that
   exists but cannot be read, or holds no owner line, stops the run before the entry or cargo exists. The child waits on a pipe and execs
   cargo only after the supervisor has recorded cargo's process group G in the entry. While cargo runs,
   the supervisor reads the process table about once per second. It looks for the end of cargo every
   20 ms, so members left behind get their TERM at once. The status stays that of cargo.
   It keeps every process of the run with its start identity: the members of group G, every
   descendant of a known member, and every process it has ever seen, also one that later leaves
   group G (a nextest test in a group of its own).
   On the first INT, TERM or HUP, or when cargo ends with members left, it sends TERM to them and to
   -G and waits up to 15 s. Then it sends KILL and waits up to 5 s. Only when no process of the run
   is left does it remove the entry and end as cargo did. Otherwise it keeps the entry and prints
   `detached: suspect: <entry>: <why>`. When the supervisor cannot rewrite the entry with a new
   member, it starts the cleanup at once, retries the write on every pass and ends red. Before it
   ends, it marks the entry with a last `lost` line (the whole text, or else that line appended in
   place), and release refuses a lost entry even when its census is empty. When no mark can be
   written either, the supervisor stays alive and repeats TERM, the grace and KILL until its own
   census proves the run empty. Its live `run` line keeps release refused until then.
3. `just lane-lock release <name>` repeats that census for every entry of the current claim, and also
   counts the recorded supervisor. Only an absent registry skips this census. A pending, malformed,
   lost or still-running entry, a census that fails, or a registry that is a link, not a directory
   or not readable appends one `suspect: <entry>: <why>` line to `.local/locks/gate/suspect` and refuses: the
   owner line stays. From then on every release refuses on its own, because the gate directory holds
   more than its owner line. `just lane-lock status` prints the suspect lines. An entry of another
   claim (another owner line, or `free` from an unlocked scoped run) is never signalled, and it is
   removed only when its census is empty. The release itself never signals a process.

**Which claim a run serves (#343).** A run that the claim did not start never blocks that claim's
release, and a run that the claim did start never escapes its census. The registry is shared by
every worktree of the clone, so the owner line alone cannot tell the two apart. Three facts decide,
once, before the entry exists:

1. After its owner create wins, `lane-lock claim` writes `<main checkout>/.local/locks/binding`:
   its exact owner line, then the canonical root of the worktree it ran in (`pwd -P` of the
   toplevel, so a symlinked path neither splits nor merges worktrees). A binding is proof only
   while its first line equals the current owner line. A release removes the binding of its own
   claim after the census and before it removes `owner`, so a re-claim never meets an old one.
2. `AE_LANE_CLAIM=<name>` names the claim a run serves. The current owner must be `<name>`;
   otherwise (a free lane, another holder, an empty or malformed value) the supervisor prints
   `detached: refused: ...`, writes no entry, starts no cargo and exits 1. The supervisor removes
   the variable before cargo starts, so no test inherits it. Use it when the run is in another
   worktree than the claim: the hp release leg claims in its root and runs `just test` in
   `<root>-wt/release` with `AE_LANE_CLAIM=<lock>`.
3. Without `AE_LANE_CLAIM`, a run serves the holder, unless a valid binding names another
   worktree: then the entry says `free`, the run prints one `detached: note:` line, and the
   holder's release neither waits for it nor signals it. Every case without proof (no binding, a
   stale one, a link, an unknown worktree) gives the run to the holder: it errs toward a held
   lock, never toward an escaped run.

The worktree is the unit of ownership: a second caller in the claimer's worktree counts as the
claim's and keeps the lock with a suspect note while it lives. The name is the proof, not the claim
incarnation: after a same-name re-claim, a run that names the name joins the new claim, and an old
entry with an identical owner line (same name, same second) keeps the new claim held.

**The compatibility residual (#343).** The fix holds only where both sides run a justfile that has
it. A claim made by an older justfile (or by hand) writes no binding, so while it holds the lane
every run without `AE_LANE_CLAIM`, from any worktree, counts as its own: a foreign run blocks its
release again, as before #343. A run started from a worktree whose justfile predates the fix
ignores the binding and `AE_LANE_CLAIM` and registers under the holder, so it blocks any claim
until that worktree is rebased. Both cases keep a lock held; neither frees a run.

A process counts only when its pid and its start identity both match (`LC_ALL=C ps -o lstart=`,
letters and digits, as #339). A reused pid is not a member, and a group number G that a new process
now leads is not this run, so neither one keeps a lock. The census is one POSIX call,
`LC_ALL=C ps -A -o pid= -o ppid= -o pgid= -o lstart=` (eight fields on macOS and on procps). A
failing `ps` or a row with another field count counts as "not empty".

**The residual.** The census misses one case: a process that leaves group G and is reparented to
pid 1 between two passes, before any pass has seen it. A pass that finds group G empty is not, by
itself, proof that every descendant has ended. macOS `ps` prints no session id, so there is no
portable census by session. A double fault also escapes: the entry and its lost mark both cannot be
written, and then the supervisor itself is killed (KILL) before its census proves empty. A member
that only the lost write would have named, and that has left group G, is then invisible to release.

**Stopping your own claimed run.** Never send TERM to the whole process group of a claimed run:
the group kill also ends the trap, so the trap never releases the lock and a suspect lock stays.
TERM to the script pid alone is not enough either: the lane supervisor (a perl child of the recipe
bash) keeps the run, for example `cargo-mutants`, alive. Do these steps in order:

1. Send TERM to the script pid.
2. Send TERM to the lane supervisor pid alone. It reaps its own children.
3. Run `just lane-lock release <name>`.
4. If the release still refuses, report the `suspect` line to the lead. The lead verifies and clears.

**Clearing a suspect lock (the lead or a human).** Read `.local/locks/gate/suspect` and the entries it names under
`.local/locks/groups/`. Check that no process of those entries is still alive: each `run`, `leader`
and `member` line names a pid and its start identity, which `LC_ALL=C ps -o lstart= -p <pid>` (letters
and digits only) must no longer show. End any survivor by its pid after that identity check, never by
a name pattern. Then remove the named entries, `.local/locks/gate/suspect`, the `owner` line and the
`gate` directory by hand. Only the lead or a human clears a suspect lock, and only after this check
shows that every named pid is gone and the `groups` entries are gone. Every other agent never clears one.

**Test seam.** `AE_GATE_REAP_TERM_SECS` and `AE_GATE_REAP_KILL_SECS` exist only so that the
acceptance tests run fast. Each is a whole number of seconds that can only shorten its wait: a value
from 1 up to the default (15 and 5) is used, and anything else gives the default. A gate never sets
them.

`just rust-fuzz-check` is part of the gate and uses its target cache. A cold registry
fetches the independent fuzz graph; `libfuzzer-sys` builds C++ even under `cargo check`,
so a C++ compiler is required. This graph remains outside product deny/vet. No nightly
or cargo-fuzz is needed; fuzz execution remains human-run (`fuzz/README.md`).

Slice Z4 retired the bash suites. Every `tests/integration` section and every live
`tests/unit` block was matched against a Rust test that already proved the same invariant,
or ported as one. What was ported is BEHAVIOUR, not test count: one strong end-to-end test
per invariant, driving the real binary against a real tmux server, rather than a
transliteration of a 40-assertion bash section.

`tests/it` runs against real servers. Every scratch root comes from one owner,
`cli::OwnedScratch::root`: `<base>/ae<pid>.<start>/<family>.<tag>`, the base `AE_TEST_TMPDIR` or
`/tmp` — short, because a tmux socket beneath it must fit `sun_path` (104 bytes on macOS), and
the owner refuses a root that leaves no room. The root is registered with the lane's reaper
before any tmux starts there, and its `Drop` kills every server beneath it before removing it.
The namespace carries the PID and a compact encoding of the process start time. Both reapers
match the recorded start time to the namespace before touching its sockets or files. A legacy
PID-only namespace is reaped only when the PID is absent.
A test killed outright is reaped when its lane exits, unless an orphaned child still holds its
root 30 s later: then the lane fails and keeps itself, and the next lane retries the reap.
A root the sweep cannot delete because a child is still writing into it is named (`note:
kept …`) and left for the next lane: that transient race never turns an all-green lane red.
A lane start and a lane exit also sweep the dead owners' unregistered roots (`ae<pid>.<start>`, `ae-it-<pid>`,
`ae-it-shadow-<pid>`, `ae-it-tmux-<pid>`, plain directories of this uid whose pid is gone, as
`owner_is_dead` decides): a test killed between a `chmod` and its restore leaves directories at
0555, so such a root is repaired (`find -type d`, no link followed) before it is removed, and
the lane no longer names the same root at every start. The sweep is bounded and never fails the
lane: a 20 s budget that starts on entry and is checked before every entry (live roots and foreign
names included), at most 512 entries examined and 64 roots acted on per call, each external step
under `timeout` or `gtimeout` (without either it does not run and says so at the first dead root,
and runs no external probe), and one `note: stale scratch sweep stopped …` line when it stops early
or a step times out. The timeout state belongs to the sweep and is reset when it ends, so the
registry reap after it is never affected. Each root is judged and acted on alone, never from a
list gathered earlier: its owner, inode and age are proved before its socket scan, again after the
scan and before each socket is touched, and again before its repair and its removal. A pid that
came back or a path that was replaced while the sweep worked is left alone, and a probe that fails
or times out proves nothing.
`cli::no_test_file_rolls_its_own_scratch_root` refuses a root built by hand. Parallelism is
config: a bare `cargo nextest run` with no `NEXTEST_TEST_THREADS` exported runs at most four
tests (`.config/nextest.toml`; the isolated lane sizes itself below and reaches its lane ceiling only on a
quiet machine), `just rust-mutants` one
mutant at a time on at most two tests, each killed after 60 s (the nextest `mutants` profile,
which `.cargo/mutants.toml` selects, with SIGKILL at the bound and no grace period;
`NEXTEST_TEST_THREADS=1` tightens it, and the lane caps anything wider than two. Arguments
after the lane's `--` reach nextest as typed, so `-- --test-threads N` is the explicit,
unscanned way past the cap). Three named tests are the one finite exception: each is killed
after 180 s (90 s x 2, grace zero) by its own block in the same profile, because they passed
in 67-87 s in a whole-gate run and the 60 s kill ended valid runs (#234). A timeout is
termination and never a caught mutant, and a hang costs up to 120 s more per mutant for each of
them. `the_mutants_timeout_exceptions_are_named_and_finite` (`tests/it/gate.rs`) reads the
config and the test names compiled into its own binary, which it lists once with `--list
--format terse` under a 30 s bound; the listing must exit 0 with an EMPTY stderr, so a benign
new startup line on stderr makes the guard fail closed until the cause is read. It refuses any
other name, selector, kill, grace, default or linux timeout change, or form it cannot classify;
widening needs an explicit ruling and a policy amendment. A mutant that grows a buffer without bound outruns any timeout (about
2 GB/s, and macOS has no usable rlimit), so the mutants lane also polls its `cargo-mutants`
subtree twice a second and SIGKILLs a test binary above `AE_MUTANTS_RSS_MAX_MB` (default 2048),
printing the kill and appending it to `mutants.out/ae-rss-kills.log`: nextest sees a failed test,
so cargo-mutants calls that mutant caught; a freeze reclassifies it from the receipt as memory
growth.

ONE helper sizes every heavy recipe. The `SIZING` shell text in the `justfile` is included by the test lane, `rust-lint` and `rust-fuzz-check`, so the arithmetic exists once and `tests/it/gate.rs` pins that no recipe carries a copy. `rust-lint` and `rust-fuzz-check` run cargo at nice 10 with `CARGO_BUILD_JOBS` from it (the fuzz check then caps itself at four jobs), and the doctest step of the lane takes `--test-threads` from the lane's thread count: without it rustdoc starts one doctest per core (12 of 12 at once measured in a scratch crate, 2 with the flag). The sizing starts at the free
cores: `jobs-budget` when that helper is on PATH and prints one positive integer of at most
three digits, else the online CPU count. Each count is the LEAST of its ceilings. Threads:
`jobs-budget` (the CPU count without it), the lane ceiling (`lane_threads` in `SIZING`, sixteen: the thread matrix of the speed plan measured 111 s
at 16 threads against 132 s at 12 on its sample, with no failure) and an inherited
`NEXTEST_TEST_THREADS`. The lane then reads load1 once at its start: above `load_ceiling` (14, the start ceiling of
a gate) or unreadable it lowers the threads to `loaded_threads` (eight, the old default) and says so on stderr
(`lane test: load1 21.30 is above 14: nextest threads at most 8`, and `was 12, capped` in the sizing line when it
lowered anything). That guard only lowers: it never refuses, waits or aborts, because an unattended gate has to
start, and an explicit `AE_TEST_THREADS` replaces it with the rest of the rule. The three values are named once
each at the top of the helper, so a new ceiling is a one-line change. Cargo jobs: `jobs-budget` and an inherited `CARGO_BUILD_JOBS`
(without `jobs-budget` there is no live ceiling and an inherited value stands, else cargo's own
default). An inherited export can lower a lane and never lift it: a shell profile that exports a
wide count (a fixed 16, say) cannot push a gate past what is free. Only
one positive integer of at most three digits is a ceiling; a relative value (`-2`), `num-cpus`,
`default` or an oversize one is no ceiling, is reported as ignored and never enters the
arithmetic, and the lane falls back to the budget path. The lane exports the result, so it also
overrides a `[build] jobs` in a cargo config. The deliberate per-run override is the lane's own
`AE_TEST_THREADS` and `AE_TEST_JOBS` (one positive integer of at most three digits each; a
malformed one refuses with status 2): it REPLACES the rule, so it can lift a count, and the mutants lane still caps
threads at two. The choice and every ceiling that applied print on stderr, as `threads 6
(budget; env 16)` (the budget set it, an inherited 16 was above), `threads 3 (env; budget 6)`
(the inherited 3 was lower), `threads 6 (budget; env -2 ignored)` or `override`; an unset jobs
value reads `unset (cargo default)`. A bare `cargo nextest run` outside the lane is NOT sized
by any of this: nextest reads `NEXTEST_TEST_THREADS` from the environment before the config
default, so a shell that exports the variable (a fixed 16, or `-2` meaning the CPU
count minus two) runs that many tests whatever `.config/nextest.toml` says, and the four applies
only where nothing is exported (CI, a bare clone). Run the gate through `just test`, or pass
`--test-threads`. The full test, coverage and mutants runs start
cargo at `nice -n 10` (a filtered `just _tmux-isolated test -E <filterset>` does not). The lane runs cargo in a session of
its own, with no controlling terminal, so no test can take the terminal `just test` was typed
in for a tmux pane it sits in (#149); a `cargo nextest` run straight from a terminal has no
such guarantee. Ctrl-C still stops cargo, because the lane passes the signal on; Ctrl-Z
suspends only `just`, never the detached cargo. `doctor::doctor_refresh_republishes_the_shims_the_manifest_and_the_core_pin`
is the canary for the link set: it clobbers a helper, refreshes, and pins the link targets
against what the core links at launch, so the refresh entry and the launch entry cannot
drift. It asserts the set is EXACTLY the core's list, never `>= N`, so an artifact quietly
appearing or vanishing is a failure rather than a different number.

### The merge gate

The human ruled on 2026-11-12 that a merge runs only the relevant tests, and that a release runs
the whole suite on the hp and the Mac boundary subset on the Mac (docs/history.md §10, "Release
tests on two machines"). `just test-affected` is that merge gate, model M1: it follows one hop
from the change to the tests. It measures the change from `git merge-base HEAD <base>` (`base=main`
by default) and runs, in this order:

1. `rust-fmt-check`, `rust-lint` and `rust-fuzz-check`, as `just test` runs them.
2. The selection. The recipe writes the change as framed records (paths, statuses, the text of
   every `.rs` file under `src/` and `tests/`, the merge-base text of each modified one), and the
   selector `examples/affected.rs` answers with one verdict. The selector source is
   `tests/it/gate/affected.rs`, and `tests/it/gate/affected/` holds its frozen acceptance.
3. A subset verdict runs every unit test, the guard modules `doors`, `floor` and `gate` and the
   integration modules the change reaches, through the lane's filtered arm, and then the doctests
   when a `src/` file changed. A whole verdict runs the bare lane, which runs the doctests itself.
4. `just check` when `install` changed, under both verdicts.

The checkout must be clean (untracked files count), and HEAD and its tree must stay the same from
the start to the end. Otherwise, and when git cannot say, the recipe prints one
`test-affected: refused: <why>` line and exits 1. A green run writes a merge-gate receipt, never the
whole gate receipt: only a whole `just test` vouches for a tree as a whole (see
[The gate receipt](#the-gate-receipt)). A release may stand on the merge-gate receipt of its exact
tree when its base is whole-green ([Release proof](#release-proof), proof B).

The recipe needs bash 4.4 or newer. Under an older bash, such as the macOS stock `/bin/bash` 3.2,
its first command prints `test-affected: refused: needs bash 4.4 or newer, found <version>` and
exits 1, before bash reads any syntax it cannot parse. Without that refusal, bash 3.2 stops at the
first such construct and exits 0 through the recipe's `EXIT` trap (#337). Put Homebrew bash first on
`PATH` (`/opt/homebrew/bin` on Apple Silicon) for the run. `tests/it/gate/bashfloor.rs` pins the
refusal and the rule that every recipe with bash 4 syntax opens with it.

**What a change selects.** A changed integration file selects every module that owns it. A changed
library module selects the integration files that name it: an `ae::` path to it or below it, a
`use ae::…` of it, or a name that `src/lib.rs` or its parent module re-exports from it with
`pub use`. Every changed path is also data: an `include!`, `include_str!` or `include_bytes!`, a
`#[path]` or a string literal that names it (or its base name) selects the reader, and a library
module that includes it counts as changed. A change under `tests/fixtures/<dir>/` also selects
integration modules that name that directory or another file inside it, including direct
consumers of library modules that include those fixture files. If no rule can place the changed
fixture, the whole lane runs. A checked-in source view can name a read set by its root.
`source_view::tree()` matches Rust files under `src/` and `tests/`. `product()` matches the
Rust sources it classifies under `src/`. `module_family()` matches its literal root file and the
Rust files in the matching directory. A filesystem reader with a known checkout directory matches
the files beneath it, including non-Rust files. The selector follows literal path joins and uses
the known directory when a later join is computed. Docs, top-level Markdown, `config.sample`,
`fuzz/` and `.config/macos-subset` add nothing when nobody names them. A selected module becomes
a filter term when a test name is under it, or when a `macro_rules!` body in it writes a
`#[test] fn $name`. A selected module with neither is explained by its `why` lines and adds no
term.

**What runs the whole lane.** Each reason prints as `test-affected: whole: <id>: <detail>`:
`selector-source` (the selector, its walk or its example), `build-input` (`Cargo.toml`,
`Cargo.lock`, `build.rs`, `rust-toolchain.toml`, `.cargo/`), `justfile`, `config` (`.config/`
except the Mac manifest), `crate-root` (a change to `src/main.rs`, or to `src/lib.rs` or
`tests/it/main.rs` other than an added `mod` of an added file), `module-map` (a file whose owners
change), `shared-rig` (a changed item other than a `#[test]` fn in an integration file that other
modules reference), `deleted` and `renamed` (a Rust file), `macro` (a changed `macro_rules!`),
`source-view` (a checkout source read with an unresolved path or no selectable integration owner),
`unknown-path` (a path no rule places) and `stream` (a change stream the selector cannot decode). A
failed producer, a failed selector or an answer that is not exactly the protocol runs the whole lane
and `just check` too (`producer`, `selector-exit`, `selector-output`): nothing then says that
`install` did not change. A symlink or non-regular Rust source file fails the producer before it
opens the file.

A slice that touched the justfile, `fuzz/`, `.config/macos-subset` or a `tests/it` module list
runs `just guards`, under a lane claim on a shared host, before its first whole-lane gate, so a
missing registration fails in minutes.

**The M1 gaps.** The human accepted three, with the release's whole hp run as the backstop. A
release under the merge-gate proof (owner decision D37) has no such backstop for the change since
its whole-green base, and its CHANGELOG.md entry names the gap instead:

- a test that reaches a changed module only through another module (A → B → C);
- a test that drives only the binary: most integration tests run `ae` as a process and name no
  library module (3752 of 4022 when the plan was measured);
- a path built at run time or by a macro with no checkout source reference for the selector to see.

Every subset prints `test-affected: not selected: <N> of <M> integration tests (M1 gap)`: the
statically enumerated integration tests outside every selected module. A test that a macro writes
has no static name, so the counter leaves it out on both sides.

`just test-affected print=yes` measures the working tree instead, staged, unstaged and untracked
changes included. It prints the selector's answer with every reason and every `why` line (owner,
`file:line`, rule, target). It runs no test but may compile the selector, so run it inside a lane
claim or at low load.

**Dry runs.** The selector on five slices that landed before it, 2026-11-13:

| Slice | Range | Verdict | Selection | Not selected (slice tree) | Selected tests (current inventory) | Subset nextest on the hp |
|---|---|---|---|---|---|---|
| wtgc | `6812606a..cf7fa4ff` | whole: `crate-root` `src/lib.rs`, `justfile` | 8.4 s | — | all | whole lane |
| seatproof | `7b65e90c..d067f40d` | subset: `seatproof_spec` + guards, no doctests | 8.4 s | 3756 of 3974 | 6479 of 10289 | 180.5 s |
| cliword | `7e533bcd..5c6b51a9` | subset: 27 owners in 26 terms (`cli`, `entry`, `session_launch`, …), doctests | 8.6 s | 3035 of 3978 | 7234 of 10289 | 269.5 s + doctests |
| paneerr | `27c863c6..dfb95d41` | subset: 21 owners (`transport`, `session_launch`, …), doctests | 8.9 s | 3145 of 4026 | 7140 of 10289 | 336.2 s + doctests |
| chatday | `e21d2ba5..86a0863d` | whole: `shared-rig` `tests/it/app_mode.rs` | 9.0 s | — | all | whole lane |

- **Selection** is the warm wall time of `just test-affected base=<base> print=yes` on the Mac at
  the slice's tip: the producer, which reads every source file, and the debug-built selector.
- **Not selected** is the selector's own counter on the slice's tree.
- **Selected tests** are list matches, not an executed gate: the slice's filterset against the
  `cargo nextest list` of the current tree (6102 unit tests, 4187 integration tests).
- **Subset nextest on the hp** is one executed run of that filterset on the current tree through
  the lane's filtered arm, with other agents' lanes running beside it. The hp listed 6478 and 7139
  tests for seatproof and paneerr, one fewer than the Mac. The doctests (110) took 7 s on the hp.
- **Whole-run reference** (a timing reference, not a green gate): the P1 whole `just test` on the
  hp on 2026-11-12 ran its nextest phase in 852.9 s for 10067 tests and ended with one failure.
- `rust-fmt-check`, `rust-lint` and `rust-fuzz-check` run in both lanes alike and are not in these
  numbers.

### The gate ledger

A whole `just test` (no filter) that ends green prints what it cost, on stderr, after the doctests:
the test count, the wall time, the TEST-SECONDS (the sum of the per-test times), the THREAD-SECONDS
(wall time times the lane's threads, so the gap to the test-seconds is the time a thread sat idle),
the 30 slowest tests and the change against the previous entry. It then appends one tab-separated
line to `.local/gate-ledger.tsv` in the MAIN checkout (found like the lane lock, so a linked worktree
writes the one ledger). The numbers come from nextest's own JUnit report, which
`[profile.default.junit]` in `.config/nextest.toml` writes to `target/nextest/<profile>/junit.xml`
in the checkout (`[store] dir`; the profile is `NEXTEST_PROFILE` or `default`, `CARGO_TARGET_DIR` does
not move it, and the justfile names it once, in `NEXTEST_JUNIT`); the
lane deletes the old file before the run, so a crashed nextest cannot be read as a new one. The ledger
is a report and never a failure: a missing or unreadable report, no git checkout or an unwritable
`.local` is one `note:` line and the lane keeps the gate's exit status. A filtered run writes nothing, and
a red run never reaches the report, so the ledger holds green whole gates only. `tests/it/gate.rs` pins the report, the append from a
linked worktree, the silence of a filtered or red run and the order of the lane's commands.

### The local timings rows

Every run of `rust-lint`, `rust-fuzz-check`, `rust-deny` and of the `test` lane appends one row to
`.local/timings.tsv` in the MAIN checkout, found like the gate ledger, so a linked worktree writes the
one file and every host keeps its own. A green and a red run each write their row. The file is not the
gate ledger and not a receipt, and neither of those changes. It starts with one header line, then 18
tab-separated fields per row: `schema utc recipe step seconds exit commit tree os arch host_class cpu
cores mem_gib jobs target kind tests`. `utc` is the start, `seconds` whole seconds, `exit` the recipe's
own status, `jobs` the cargo jobs the step used, and `tests` the JUnit count of a green whole lane
run only. A lane row names its caller where the caller can carry a label: `test-macos` (kind
`subset`) and `test-affected` (kind `whole` or `subset`). `rust-test`, `guards` and `_pre-test` keep
their pinned texts, so their rows say `test` with kind `whole` or `filtered`.

The derived row holds no hostname, user or home path. `host_class` is derived as
`<os>-<arch>-<cores>c`, for example `linux-x64-12c`, and a valid one-line `.local/timings.host`
(`^[a-z][a-z0-9-]{0,23}$`) overrides it. The override is written into every row as it is, so choose a
class word that names no host or person, such as `build-a`.

A status 0 is a green row only after the recipe's last command. A signal outside a `nest` step ends
the shell with the previous command's 0, so each instrumented recipe and the `test` arm end with
`timings_done`. A 0 without it writes no row: a run that a signal ended there is missing from the file,
which is the named gap for such aborts. Any other status is written as it is. The lane writes from its
cleanup on every exit path, with the status that path exits with, so a green test run whose cleanup
fails has a row with exit 1.

The row is a report and never a failure. A symlinked or unwritable target is one `note: timings row not
written:` line, and the recipe keeps its status and its signal. The file I/O runs in a subshell that
ignores SIGXFSZ and SIGPIPE, so a file-size limit or a closed stderr fails only the row. Appends take no
lock. Past 4 MiB one writer rotates: it wins the nonblocking exclusive create of `.local/timings.rotate`
(`set -C`, because uutils `mkdir` 0.10.0 on Ubuntu 26.04 was seen to report success to two racing
callers), checks the size again and moves the file whole to `.local/timings.old.tsv`. A losing writer
only appends, and anything already at that path, such as a FIFO, loses. A writer killed while it
holds the election leaves that file, and rotation stops until a human runs `rm .local/timings.rotate`;
past 10 minutes each over-cap write prints one note about it. An append between a rotation and the new
header creates the file without its header. Every row names its schema, so a reader accepts a
header-less file. The writes are best effort on a full disk, and after an ENOSPC short write without LF
the slice 2 reader resyncs at the next `ae-timings/1` + tab prefix, even mid-line, and keeps a record
only when it matches the row grammar.

`AE_TIMINGS=off` writes nothing and says nothing; the gate tests that run a recipe in the real checkout
set it, so a test run leaves the real file alone. Named gap: `rust-fmt-check`, `lint` and `format-check`
end in `exec`, which an `EXIT` trap does not survive, so they and `check` write no row.
`tests/it/gate/timings_spec.rs` pins the row, the rotation, the concurrent appends and the instrumented
set. `tests/it/gate/timings_regress.rs` pins the signal abort, the failing cleanup, the rotation race
and the file-size limit.

### Repeats of failed tests

A whole `just test` and `just test-macos` do not lose a complete run to one to three tests that fail
once. When nextest ends, the lane repeats only the failed tests, with the same test binaries, each one
alone and three times in a row. All repeats must pass; then the whole run goes on with the doctests,
which the Mac subset does not have, and the run writes its receipt. The first repeat that does not pass
ends the run with status 100.

The lane repeats only after a complete run of plain failures:

- nextest ended with status 100, and the JUnit report of this run holds exactly the tests that
  `cargo nextest list` names for the same selection, each once, with totals that agree. The reader
  knows the exact form of such a report and refuses every other element, attribute or total;
- one to three tests failed, each with the one type `test failure with exit code 101` (a failed
  assertion or a panic) and a name of at most 256 bytes; every other test is a plain pass;
- the checkout was clean when the run started, and HEAD, the tree and its cleanliness stay the same
  before every repeat and after the last one. Untracked files count whatever `status.showUntrackedFiles`
  says, and a `git status` that fails counts as a change;
- the sha256 of every test binary and of the product binary is the same before the first repeat and
  after the last one.

Everything else keeps the status of nextest, and one `repeat: refused: <why>` line names the reason: a
test that the per-test timeout ended, an abort, a signal, a failure that leaked, a fourth failure, a
build error, a skipped, missing or foreign test. `just test-affected` (also with a whole verdict),
`just pre`, `just guards`, the stress and mutation lanes and every filtered run never repeat.

The name of the lane decides: `test` without arguments and `test-subset` (for `just test-macos`) may
repeat, `test-once` (for a whole `just test-affected`) may not. No environment variable changes that.

`.config/nextest.toml` and the justfile hold no nextest retries and no timeout that counts as a pass,
because the report could not show them. The lane also clears inherited `NEXTEST_RETRIES` and
`NEXTEST_FLAKY_RESULT`.

**Leaks.** A test that passes but leaves a handle open counts as a pass in the first run, as in every
green run: nextest counts it so, and its report shows no difference. A repeat is stricter: a repeated
test that leaks has failed.

**Reports.** The run and each repeat write their report into the scratch of the lane, through a copy of
`.config/nextest.toml`. The repeats, the gate ledger and the timings row read only that report, so
another run in the same checkout cannot supply or replace it. As its last act, after all waits of its
cleanup, the lane puts the report of the first run at `target/nextest/<profile>/junit.xml`. If it cannot,
it keeps the report and one `note:` line names the place, and a run with repeats ends with status 100:
repeated tests count only with the report of the first run in place.

**The result.** Every `just` process has a fresh id. After the report, the lane of a green run writes
the result of the run (its kind, HEAD, tree and repeated tests, also when there are none) to
`ae-repeats-<id>` in the same directory, for the process that started it. The receipt reads only the
result of its own lane, and `release-proof` only that of the `just test` or `just test-macos` it
started. A run without a result gets no receipt. Files older than a day are removed.

The log names each repeat (`repeat: <binary id> <test name>: pass <n> of 3`) and the sum at the end.
Repeats are never hidden: the receipt and the release notes name every repeated test.
`tests/it/gate/partial_repeat_spec.rs` is the frozen acceptance.

### The gate receipt

A whole `just test` (no filter, exit 0) on a clean committed tree ends by writing a gate-receipt:
one file, `.local/gate-receipts/<tree hash>` in the MAIN checkout (found like the lane lock, so a gate
run in a slice worktree is the one a release in the main checkout finds, and the tree hash survives a
fast-forward merge). A release reads the hp's receipt so that the whole suite runs on the hp and only
the boundary subset on the Mac (see [Release proof](#release-proof)).

The writer is the last act of `rust-check`, after its four dependencies, and nowhere else. A filtered
run, `just rust-test`, `just pre`, the bare lane and a red run never reach it, so none of them leaves a
receipt and a red run neither writes one nor touches the last one. A dirty tree (staged, unstaged or
untracked) writes none, because a receipt names a committed tree.

A receipt also vouches only for the tree the whole run tested. `just` records `HEAD`, the tree hash and
whether the tree was clean when it STARTS (the top-level `RUN_START` variable: `just` evaluates every
top-level assignment before it runs any recipe, so the snapshot precedes the first dependency of
`rust-check` without a new dependency in the gate). The writer writes only when the run started on a
clean tree and, when the run ENDS, the tree is still clean with the same `HEAD` and tree hash. It checks
a second time right before it publishes, after its slow probes. A commit, a reset or a cleanup while the
tests ran writes none, and one `gate-receipt: not written:` line says why. A change that is undone
before the run ends is invisible to this check. The snapshot costs one `git status` (without the git
lock) per `just` invocation and needs `sh` and `git` on `PATH`; outside a git checkout it is empty and
the writer writes none.

The file is published with a same-directory temp and `mv`, and read back by the strict reader first.
The receipt is a report and never a failure: an unwritable `.local` or an unreadable fact is one
`gate-receipt:` line on stderr and the gate keeps its green exit status.

The file holds fourteen `key=value` lines in a fixed order, printable ASCII, one LF each:
`version tree head lock_hash toolchain_pin rustc nextest tmux harness inventory inventory_count scratch
host time`. `lock_hash` and `toolchain_pin` are the sha256 of `Cargo.lock` and `rust-toolchain.toml`.
`inventory` is the sha256 of the sorted `cargo nextest list` lines and `inventory_count` their number.
`scratch` is the filesystem kind under the lane's scratch base (`AE_TEST_TMPDIR`, else `/tmp`: the base the lane itself uses, so a release run with another `AE_TEST_TMPDIR` than the gate costs one full gate). `harness` records seven
`name=first line of --version` entries (or `name=absent`) and never decides.

A run that repeated tests ([Repeats](#repeats-of-failed-tests)) writes `version=2`: the same lines, then
`repeated` (1 to 3) and `repeated_tests`, the `;`-joined names `<binary id> <test name>`, unique and in C
order. The Mac subset receipt below has the same two last lines in that case. The strict reader refuses
version 2 without them and version 1 with them. A run without repeats writes version 1.

A receipt is never overwritten by a red run, so a later red run does not invalidate a fresh green
receipt for the same tree: the green run tested exactly that tree, and the red one only adds that some
test is flaky or depends on the machine. Receipts are a few hundred bytes, one per gated tree, and safe
to delete at any time. `tests/it/gate/receipt_spec.rs` is the frozen acceptance for the writer and the
strict reader.

A whole green `just test-macos` on Darwin writes `.local/gate-receipts/macos-<tree>` in the main
checkout when it starts and ends on the same clean HEAD and tree with the same boundary facts.
The receipt records `kind=macos-subset`, the format version, tree, HEAD, host, OS, architecture,
tmux version, `subset_hash` (SHA-256 of `.config/macos-subset`), toolchain pin hash and UTC time.
Print-only, partial, failed and dirty runs leave existing receipts alone. The hp requires the separate
whole-suite receipt.

A cluster proof ([Release proof](#release-proof), (C)) writes the audit record
`.local/gate-receipts/cluster-<tree>` beside them. It records what the proof read and is never read
back: no file under `.local/gate-receipts` proves a cluster run.

A green `just test-affected` writes the merge-gate receipt `.local/gate-receipts/merge-<tree>` in the
main checkout, under the whole receipt's conditions: the run started on a clean committed tree, every
step ended green, and right before the publish HEAD and the tree are the same and still clean. A
`print=yes`, red or refused run, and a run whose selection named no merge-base, write none and leave an
existing one alone; a problem is one `gate-receipt: not written: <why>` line and the gate keeps its
exit status. The file holds fifteen `key=value` lines in this order, printable ASCII, one LF each, at
most 8192 bytes: `kind=merge-gate version=1 tree head base base_tree verdict selected not_selected
lock_hash toolchain_pin rustc nextest host time`. `base` is the merge-base commit the selection
measured from (not the ref name) and `base_tree` its tree. `verdict` is `subset` or `whole`. A subset
records the selector's counts (`selected` plus `not_selected` at most 999999999); a whole verdict
records `selected=all` and `not_selected=0`. The rest are the whole receipt's facts. The strict reader
refuses any other shape: a missing, duplicate or reordered key, an unknown version, a CR, NUL or
non-ASCII byte, an overlong file and counts out of bounds. It is the same bounded shell reader as for
the whole receipt and gets no cargo-fuzz target (lead ruling). `tests/it/gate/receipt_spec/relfast_spec.rs`
pins the writer and the reader.

### Release proof

The human ruled the split on 2026-11-12: during a merge only the relevant tests run, and during a
release the full suite runs only on the hp and the relevant macOS boundary subset on the Mac
(docs/history.md §10, "Release tests on two machines"). `just release` therefore never runs the whole suite on the Mac. It calls
`just release-proof expect=<head>:<tree> hp=run` with the clean pre-bump identity, after `just check`
and before `just rust-deny`.

The hp proves the tree in one of two ways, tried in this order (owner decision D37):

- **(A) the whole receipt** of this exact tree, as described below. An (A) receipt that exists but
  fails a check refuses, and never falls back to (B).
- **(B) the merge-gate proof**, only when the hp positively has no whole receipt for this tree: the
  hp's merge-gate receipt of this exact tree, measured from the newest whole-green ancestor.

**The hp half.** Run a whole green `just test` on the hp at exactly the commit you will release. It
writes `.local/gate-receipts/<tree hash>` in the hp's main checkout. `release-proof` reads that receipt
with `timeout 30 ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$AE_RELEASE_HP" ...`; it never relaxes
host-key checking. It refuses unless ALL of these hold:

- the receipt is at most 8192 bytes and parses under the strict grammar of [The gate receipt](#the-gate-receipt);
- `tree` and `head` equal the clean checkout here;
- `lock_hash`, `toolchain_pin` and `rustc` equal this Mac's values;
- the `nextest` version token equals the justfile's `NEXTEST_VERSION` pin;
- `host` equals the name the hp answered with, and it is not this Mac's `hostname -s`;
- the receipt is at most 24 h old and at most 300 s in the future (clock skew).

`tmux`, `harness`, `scratch`, `inventory` and `inventory_count` are recorded only: the two machines
differ there by design.

**Both halves at the same time.** `just release` passes `hp=run`. When the hp has a receipt for the
tree, the proof validates it first and then checks the Mac receipt. When the hp has no receipt yet,
the proof starts the hp whole run and checks the Mac receipt while it runs:

1. On the hp, `bash -s` runs a missing-only check: the receipt and its directories are not symbolic
   links, every directory on the path is readable and searchable, and the receipt does not exist. A
   receipt that exists but cannot be read refuses. So does `refs/ae-release/<head>` in the hp root, or
   an hp lane lock held as `release-<head12>`: both mean a release leg for this commit is running.
2. The Mac pushes the commit to the hp root as `refs/ae-release/<head>` (never forced; origin and its
   tags are never touched), then starts the hp leg detached under `setsid nohup`.
3. The hp leg claims the hp lane lock as `release-<head12>` (it waits at most 1800 s and honours
   `next`). Only then does it check out the commit in the warm worktree `<root>-wt/release`, which
   only the release leg uses and which must be clean on exactly that commit and tree. It deletes
   the staging ref, runs `timeout -k 60 3600 just test`, releases the lock on a normal end and writes
   `<root>/.local/release/<run>.exit` last. The run id is the head, the time and the Mac process id,
   so no attempt reads the exit record of another.
4. The Mac reuses a matching receipt or runs `just test-macos` in the foreground. It then polls the
   exit record every 30 s. It goes on only when the record names its own run, commit and tree, exit 0
   and a released lock. Then the strict receipt check above runs on the receipt the hp leg wrote.

The hp leg has no remote cancel. A red Mac subset, three lost polls in a row or an interrupt only
stops the Mac waiting and refuses; the hp leg finishes alone, and its receipt serves a later release
of the same tree. When its own timeout or a signal stops `just test`, the leg keeps the lane lock and
writes `<root>/.local/release/<run>.suspect`; the lead clears the lock after checking that nothing of
that run is left. An interrupt reaches the Mac subset exactly as it does without an hp leg, and
`just release` refuses before the bump. The Mac lane lock
stays with the caller of `just release`: the release itself claims none.
`tests/it/gate/receipt_spec/parallel_spec.rs` is the frozen acceptance for this path.

**The merge-gate proof (B).** When the hp answered the (A) query (not a timeout and not exit 255) but
handed over no receipt, `release-proof` asks the hp once more, with one fixed POSIX `sh` program on
stdin (`/bin/sh -s -- <root> <name>...`, bounded like the (A) query). The program answers the hp's
host name, then `absent`, `present` or `error` for each name: the whole receipt of this tree, its
`merge-<tree>` receipt and the whole receipts of the first-parent commits `HEAD^` to `HEAD~64`. Every
receipt it reports present is then fetched exactly like the (A) receipt. (B) is accepted only when
ALL of these hold:

- the whole receipt of this tree is `absent`, and the merge-gate receipt is `present` and parses
  strictly;
- the merge-gate receipt names this clean HEAD and tree; its `lock_hash`, `toolchain_pin` and `rustc`
  equal this Mac's, its `nextest` token equals `NEXTEST_VERSION`, its `host` is the hp that answered
  and not this Mac, and it is at most 24 h old and at most 300 s in the future;
- its `base` is on the first-parent path `HEAD^` to `HEAD~63`, with the tree `base_tree`, and no merge
  commit lies between it and HEAD;
- W, the newest whole-green commit on that path from `HEAD^` down to `base`, is exactly `base`. A
  commit is whole-green with a valid hp whole receipt of its own (the strict (A) grammar; its tree and
  HEAD; `lock_hash` and `toolchain_pin` from that commit's own `Cargo.lock` and
  `rust-toolchain.toml`; `rustc` and `nextest` equal to the merge-gate receipt's; the same hp; at most
  24 h old; without repeated tests, because a run with repeats is never a base). A canonical release bump is also whole-green when its parent holds a valid hp whole receipt of its
  own, as above, and it inherits that receipt's age (never a receipt its parent inherited); its own CHANGELOG.md marker must then be absent or the (A) line naming its parent's
  tree and no repeated test. A newer whole-green commit refuses with `run the merge gate with base=<it>`. An `error`
  status, or a receipt reported present that the hp then does not hand over, refuses (B); a receipt
  handed over but invalid is skipped;
- between W and HEAD lies at most one commit whose subject starts `chore(release)`, and that one is a
  canonical bump whose own CHANGELOG.md entry carries no merge-gate line. One merge-gate release
  therefore spends its base: the next release needs a new whole receipt.

A canonical bump has one parent and the subject `chore(release): v<YYYY.M.N>` (four-digit year,
month 1 to 12 and sequence above 0, without padding). It changes exactly the six version paths, each a
regular `100644` file. `Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`, `README.md` and
`docs/index.md` equal, byte for byte, the transform of the parent's file that `just bump` and the
release apply: the first `version` line of `Cargo.toml`, the one source-less root `ae` package of
`Cargo.lock` (a source-backed `ae` dependency keeps its version), the `ae` entry of
`fuzz/Cargo.lock` and the one release badge line. `CHANGELOG.md` opens with
the `## [v<new>] - <date>` entry, and its proof marker is the line right below that heading. A legacy
bump without a marker counts as whole.

Without (B), the proof goes on as before: with `hp=run` it starts the hp whole run, else it refuses.
The refusal reason of (B) is printed first as one `release-proof: no merge-gate proof: <why>` line.

**The cluster proof (C).** When the hp is unavailable, `just release-proof cluster=<job>:<uid>
[expect=<head>:<tree>] [record=<file>]` takes the Linux half from one Kubernetes Job instead: a
release flavor of the Job template ran a whole `just test` on exactly this commit. The operator
selects (C), and only while the hp is unavailable. A known red, malformed or still running hp run of
the same tree forbids the selection; the route itself never asks the hp. It refuses while the
justfile's `CLUSTER_PROOF` is `off`, and it combines with neither `hp=run` nor
`AE_RELEASE_HP=local`. `release` does not consume it yet: that belongs to the packaging slice, so a
host that builds both bundles is still needed for a release.
`just release-proof cluster-check=<job>:<uid>` reads and judges the same evidence, on or off, prints
`release-proof: evidence only, not a release proof: cluster job <job> for tree <tree>`, and writes no
record and no file.

The authority is release configuration the owner writes outside the repository, as for the hp. A
malformed or missing value refuses before any call:

- `AE_RELEASE_KUBE`: the absolute path of the kube client file itself, executable, outside this
  checkout (a link does not count);
- `AE_RELEASE_KUBECONFIG`: the absolute path of the kubeconfig file;
- `AE_RELEASE_KUBE_CONTEXT`, `AE_RELEASE_KUBE_SERVER` (the exact `https://` URL) and
  `AE_RELEASE_KUBE_CA_SHA256` (SHA-256 of the context's `certificate-authority-data` text);
- `AE_RELEASE_KUBE_NS` (a DNS label) and `AE_RELEASE_KUBE_PLACEMENT_SHA256` (SHA-256 of the canonical
  JSON of the Job template's `affinity`, `nodeSelector` and `tolerations`, keys sorted, compact).

Every kube call runs without an inherited `KUBECONFIG` or proxy variable, with that one client, file,
context and namespace, and is bounded to 30 s. The proof first reads the context's cluster fields,
never a credential: the context, the server and the CA digest must equal the pins, and no CA file,
`insecure-skip-tls-verify`, `tls-server-name` or `proxy-url` may be set. Then it reads the Job, the
Pods its controller UID selects, the container log, the Pod and the Job again into a private
temporary directory, each within its cap (256 KiB of JSON, 32 MiB of log). A failed call, a timeout
or a cap hit refuses, and so does a kubeconfig whose SHA-256 changed while it read.

This tree's own verifier judges the five replies: `cargo run --locked --quiet --example
cluster_proof`, at `nice -n 10` and sized like the lane (`src/l2_model/cluster_proof.rs`). It refuses
unless the Job is this selection's, labeled and annotated with this HEAD and tree, run by the built-in
Job controller with one Pod and no retry, and complete; the one Pod it owns ran the pinned image, the
pinned workload (the container, its environment, the volumes and the two reviewed script digests) on
a node the pinned placement allows, and exited 0; the times are in order and recent; the termination
message carries the run's exit, the SHA-256 of the whole log and the receipt; and the log's framed
inventories equal what the run executed, identity by identity, for nextest and for the doctests. The
receipt the run wrote then passes the hp's receipt checks above, with the Pod as the writer, and it
must be version 1: the cluster line names no repeated tests, so a cluster run that repeated a test
proves nothing. The script digests stay empty until the reviewed proof template's are recorded, so
every verdict refuses until then.

The Mac half runs as for (A), but like (B) it takes no Mac subset that repeated a test. The proof line
is `Release proof: cluster whole receipt of <tree>, job <job>`, and `release-proof` writes the audit
record `.local/gate-receipts/cluster-<tree>` (the job, its UID, the Pod and its UID, the image, the
node, the counts and the digests of the client and the kubeconfig). No reader ever takes that file as
proof. A canonical release bump whose marker is that line must name its parent's tree, never inherits
a whole receipt for (B), and may be the one bump between W and HEAD.

**The proof line.** Every proof prints one canonical line, prefixed `release-proof: `:

- `Release proof: hp whole receipt of <tree>` for (A), also after the parallel hp leg. When tests were
  repeated, the line goes on with `; repeated 3 times after one failure: Linux <name>, <name> and macOS
  <name>`, without the part of a machine that repeated nothing;
- `Release proof: hp merge gate on base <W>, whole receipt age <s>s, not selected: <N> of <M>` for
  (B); a whole merge-gate verdict prints `not selected: 0 of all`, and a base receipt dated up to
  300 s in the future prints age `0s`;
- `Release proof: cluster whole receipt of <tree>, job ae-<16 hex>-<1-3>` for (C);
- `Release proof: DEVIATION, whole suite on this Mac (AE_RELEASE_HP=local)` for the human-only
  override.

`release-proof record=<file>` also writes that line to the file. `just release` passes a temporary
file, so the progress of the proof stays live on stdout. It checks the line before `just rust-deny`,
writes it right below the one `## [v<version>] - ` heading of the new CHANGELOG.md entry after
git-cliff, and opens the release notes with it. The guard above reads a bump's marker from that
bump commit's own CHANGELOG.md, so a later git-cliff run cannot erase it.

**The Mac half.** `release-proof` reuses the local subset receipt when it parses strictly, is at most
24 h old, and matches the current HEAD, tree, host, Darwin, architecture, tmux version, subset hash
and toolchain pin hash. The merge-gate proof (B) refuses a subset that repeated tests, because its line
cannot name them. It prints the receipt path and age on a match. On a miss, it prints why and
runs `just test-macos`.

`just test-macos` runs every unit test plus the integration modules and exact tests
`.config/macos-subset` names: the tests that touch what differs on a Mac (OS conditionals, the process
table, real tmux clients, justfile recipes, fsync, the clipboard, archive tools). The guard
`tests/it/gate/macos_subset.rs` derives that boundary from the source, and the gate refuses a manifest
that misses a marker site, a member of the nextest `tmux-clients` group or a shared boundary helper
that lacks both a pin and a proven normal caller selected by a module, test or history row.
The guard excludes child modes and conservatively requires a pin for ignored or conditional tests
unless another normal caller qualifies. If the last independent caller disappears, pin a test
that provably calls the helper. Every explicit pin stays checked, including ignored smoke tests.
A helper pin covers only its own helper. `just test-macos print=yes` prints the filterset and the
selected tests and runs nothing (on a MacBook that refuses builds, the filterset only). The lane adds the `gate::macos_subset` guard to the rendered
filterset itself, so a valid sparse manifest that drops `module gate` still runs its own guard.
`just pre` and `just test-affected` select it through the `gate` module. A scoped run of your own
(`just _tmux-isolated test -E <filterset>`) selects only what you name: after you add an
integration module, a test or a boundary site, append `| test(/^gate::macos_subset/)` to it, so a
manifest gap fails in seconds and not at the final gate.

**The identity.** The checkout must be clean (no staged, unstaged or untracked change) and keep the
same HEAD and tree while the hp is asked, while the subset runs and through `just rust-deny`; the
release rechecks it right before `just bump`. Any change, and any git read that fails, refuses.

**Configuration.** `AE_RELEASE_HP` names the hp as `host` or `user@host`, and `AE_RELEASE_HP_ROOT` is
the absolute path of the hp's main checkout (no `..` segment). Neither has a default and neither lives
in a tracked file: an unset or malformed value refuses before any ssh, and the release refuses in its
pre-flight. Every refusal is one `release-proof: refused: <why>` line and exit 1. Nothing falls back to
the whole suite on the Mac. `AE_RELEASE_HP_PATH` is optional: a `:`-separated list of absolute
directories that the hp leg puts in front of its `PATH`, for an hp whose non-interactive ssh shell
does not find `just` or the pinned tools.

**The human-only override.** `AE_RELEASE_HP=local` releases without the hp. It prints
`release-proof: DEVIATION: whole suite on this Mac, no hp proof`. A fresh local receipt of this tree
(the old local match: same host, every deciding fact equal, at most 24 h old) then vouches without a
test run; otherwise the whole `just test` runs on the Mac, and `just test-macos` does not run again.
A run or a receipt with repeated tests refuses here, because the DEVIATION line cannot name them.
Agents never set `AE_RELEASE_HP=local`: it is the human's call when the hp is unavailable.

After the proof, `rust-fmt-check`, `rust-lint`, `rust-fuzz-check` and the doctests run again on the
bumped tree, and `cargo check --locked`, the bundles and a bounded smoke of the built binary
(`--version` and `doctor`, 10 s each) follow. The bump moves the ae version that `fuzz/Cargo.lock`
records, and `rust-fuzz-check` runs `--locked`, so the release refreshes that lock and proves that only
the ae version changed right after the bump, before the first of those checks. After the fuzz-lock
refresh and before the version commit the release proves that every tracked path that differs from
HEAD is one of the six version paths (`Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`, `README.md`,
`docs/index.md`, `CHANGELOG.md`); any other path stops the release by name, before the commit and the
tag. `tests/it/gate/receipt_spec/releaseproof_spec.rs` and `tests/it/gate/macos_subset_spec.rs` are
the frozen acceptance for this section.

### A release from a directory

`just release` needs the hp over ssh and builds here. Two recipes cover the case that the tests and the
builds ran on other machines and only their files arrived. Neither compiles, pushes, tags or publishes,
so both run on a machine that refuses builds.

**The directory is trusted input.** The recipes prove that its files fit this exact commit. They do not
prove who wrote them: the caller has authenticated where the bytes came from. A directory alone never
authorizes a publication.

1. `just release-prepare proof=<dir>` on a clean HEAD P. The directory holds `suite/receipt` (the whole
   suite) and `mac/receipt` (the Mac boundary subset) of P, each beside a `host` file with the name of the
   machine that wrote it. The checks are those of proof (A): tree, HEAD, `Cargo.lock`, toolchain pin,
   nextest, subset manifest, host and an age of at most 24 h. A receipt written on this machine refuses.
   The recipe makes the release commit B in a private worktree, with the same six version paths, and
   leaves it on the new branch `release-candidate-v<version>`. The notes are
   `dist/RELEASE_NOTES-<B>.md`. Proof lines of earlier releases stay under their headings. This checkout
   keeps its HEAD, index and files.
2. Build the bundles of B with `just bundles` on a machine that may build, and bring them here with a
   file `manifest`: `commit=<B>`, `tree=<tree of B>`, then one `sha256  name` line for each bundle in
   name order.
3. `just release-verify bundles=<dir>` with HEAD at B. It reads each bundle once, as data, checks its
   members, modes, owners, inner checksums, platform and version, and writes `SHA256SUMS` for the bytes it
   read.

Every refusal is one `release-prepare: refused: <why>` or `release-verify: refused: <why>` line and exit 1.
A private worktree that git cannot remove plainly stays, and one line names it.

**Published bytes name no build account.** `bundle` writes neutral owners into the archive, and `bundles`
maps the cargo home, the rustup home and the checkout to fixed names with compiler flags. A build path
that holds a blank refuses.

### Stress runs

A flake hunt repeats the REAL tests under bounds; it never loads the machine on purpose.
`just rust-stress <filterset> [count] [secs]` is the one recipe for it: nextest
`--stress-count` over one named filterset (a module or a test, not the suite) in the isolated
lane. Every bound is in the recipe: it refuses to start while load1 is above 14 (the start
ceiling of a gate) or unreadable, before any lane state exists; `--test-threads` is the lane's
sizing above (the least of the live budget, the lane ceiling and an inherited export); cargo
runs at `nice -n 10` under `timeout -k 5 <secs>`, so the bound ends the whole process group
(status 124) and the lane's cleanup reaps the scratch and its tmux servers; the count is at most
three digits and the bound at most five. The test-group caps in `.config/nextest.toml` apply
unchanged. `tests/it/gate.rs` pins the refusal at 14.01 against the start at 14.00, the exact
argv, the niceness, the 124 and that no child of cargo survives. Synthetic CPU burners (a
matrix of `yes > /dev/null`, busy loops) are not committed and not a flake signal: they measure
the scheduler, not the tests. The same rule applies to any ad-hoc stress run: size it with
`jobs-budget`, nice 10, a timeout, a start at load1 14 or lower and no child left behind.

The exit status of nextest 0.9.143 is no verdict for a stress run: with fail-fast off it exits 0
when the LAST iteration passed, whatever the earlier ones did (fixed upstream in 0.9.148, issue
327). So the lane deletes the old `target/nextest/default/junit.xml` first, refuses to start if it
stays, and after a zero exit reads the fresh report: each `<testsuite name="<binary>@stress-N">`
is one binary in one iteration. Every iteration must be there with tests in it and none may carry a
failure, an error or a retry that only passed. A failed iteration exits 100 (nextest's own
failed-run status). An iteration that did not run, or a report that is missing, a symlink or cut
short, exits 1. Both name the iterations from 1, as nextest's log counts them. A non-zero status
from nextest or the bound (124) is the lane's status and is named. `tests/it/gate.rs` pins both
(`a_stress_run_fails_when_the_report_shows_a_failed_or_missing_iteration` and
`a_stress_run_judges_only_a_fresh_report_and_keeps_nextests_own_status`).

Each `just rust-mutants` invocation uses a fresh `target` below its lane scratch
for both Cargo final and intermediate artifacts. The lane replaces inherited
`CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR`, overriding
ordinary Cargo file config. Explicit Cargo argument redirects, including extra
Cargo arguments in `mutants.toml`, remain the caller's responsibility and sit
outside this guarantee. Existing pass-through stays unchanged and Cargo decides
precedence. The location of `mutants.out` stays unchanged.

This builds cold each time and can consume several GB under `AE_TEST_TMPDIR`
(default `/tmp`). Normal lane cleanup removes those artifacts; SIGKILL leftovers
can remain until a later lane successfully reaps them. Mutants refuses `{` or `}`
in its scratch path before Cargo starts, because Cargo templates build-dir paths.
The existing RSS matcher splits the executable path at whitespace, so use an
unspaced scratch base to retain that protection.

Three modules are about the REPOSITORY rather than the product:

* `tests/it/doors.rs` — the capability boundary. `clippy.toml` denies
  `std::process::Command` and a short list of `std::fs` readers outside a named few files;
  these tests ask clippy itself, under `--force-warn`, whether that still holds, and pin
  that `git` and `ps` each have exactly one product caller. Registered below it,
  `tests/it/doors/layers.rs` is the LAYER RATCHET: every top-level module has a reviewed
  layer, and a `crate::` path that names a higher layer must be pinned in
  `tests/it/doors/layers_allow.rs` (exact file, spelling and count, so the pins only
  shrink; the typed argv seals of the door layer are listed apart as permanent
  handshakes). It reads path spellings only, and its doc comment states what it does not
  see. It runs in every `just test-affected` because it lives under `doors`.
  `tests/it/doors/layers_map.rs` keeps the contract's `### Layer map` equal to the
  ratchet's module-to-layer table, in both directions.
* `tests/it/gate.rs` — the two build files ae owns. It proves the `lint` recipe redirects
  shellcheck's stdin (issue #67: the linter reads fd 0, an agent harness hands it a socket,
  and the process then blocks forever), that `install` carries no GNU-only coreutils, that
  the `bundle` recipe is the one definition of a bundle, that `just bump` derives its
  sequence from the tags, that the musl cross compiler has one spelling across the justfile
  and `.cargo/config.toml`, and that `just release` proves its push rights before the bump
  and builds both bundles before the tag. It also pins the dev profile's line-table
  debuginfo and the opt-in `debugging` profile, proves with a real panic that `file:line`
  survives for an ae frame and a dependency frame, and proves both clippy guards run their
  child cargo with `CARGO_INCREMENTAL=0`.
* `tests/it/parity.rs` — the suite's ONE child-process door. It was the plumbing of a
  bash-versus-core parity harness; the harness went with the bash it compared against, and
  the door stayed because every real-server test runs through it.

Every guard in those three is exercised against deliberately broken input as well as the
real file. A rule that matches nothing is indistinguishable from a clean tree, so the red
cases are the half that makes a green run mean something.

### Live harness smoke

Every other test drives a fake tool. Vendors change their TUI, argv and session stores weekly, so
ae's adapter rows (input readiness, frame classifier, id capture, exact resume) can break silently
and the first witness is a live seat. `just harness-smoke` asks the REAL binaries, with their real
logins, on demand. It is **never part of the gate**: not a dependency of `test`, `pre`,
`rust-check`, mutants or CI. The live tests behind it (`tests/it/harness_smoke.rs` and `tests/it/slim_smoke_spec.rs`) are
`#[ignore]`d and need `AE_HARNESS_SMOKE=1`, which only the recipe sets; `tests/it/gate.rs` pins
that no other recipe or config can reach them.

Per tool, through the public verbs, in a scratch world (private tmux socket, scratch `AE_HOME` and
`CONFIG_FILE`, never the `ae` server, `~/.ae` or `ae-dev`; the real `HOME` carries the logins):
`bin` → `version` → `launch` → `ready` (a quiet input frame: the classifier says idle, or it is a
fresh claude start before its first turn, which the classifier cannot judge; any other frame it has
no verdict for, such as a running compaction, is not quiet) → `id` (session id captured) → `turn1`
(sent only into a quiet frame; one delivered turn, answered) → `idle` (the classifier proves a
finished turn) → `stop` → `resume` (same id, journal says resumed) →
`turn2` (a recall turn: the resumed conversation must still hold turn1's answer). `stop` needs the
product's strict absence proof; `resume` needs a NEW parsed `conversation-resumed` decision for the
same id in ae's journal (`conversation-unproven` for a tool whose store has no probe, where the
recall turn is the proof). A tool reads `PASS` only when every step passed; `FAIL(step)`,
`LIMIT(step)` (a vendor usage line) and `SKIP(step)` (not installed, or no frame grammar to
observe) name the step. Nothing is green by omission. Exit status is non-zero on any FAIL.

Spend: this runner sends two short turns per tool, never retried, on the cheapest model each; ae's
own launch turn (codex's registration turn on create, and a resume turn only when ae cannot prove
the resume exact or owes the seat something) comes on top. The report
counts both: `runner=` is what this runner sent, `ae=` the launch/resume ATTEMPTS that carry ae's
own turn (an upper bound: its delivery is not observed, and a tool that was absent or never
launched counts none). Knobs: `AE_HARNESS_SMOKE_TOOLS` (default `claude,codex,muse,opencode`;
`agy`, `grok`, `gemini` are opt-in; an unknown, empty or repeated name refuses before any state is
created), `AE_HARNESS_SMOKE_<TOOL>_CMD` (the profile command), `AE_HARNESS_SMOKE_CLAUDE_HOME` (the
claude login, for example `~/.claude-work`), `AE_HARNESS_SMOKE_STEP_SECS`, `_TOOL_SECS`,
`_TOTAL_SECS` (a tool started late gets only what is left of the total), `AE_HARNESS_SMOKE_REPORT`
(a directory for the TSV report; asked for and unwritable is a failure). Raw tool output is never
printed: a version is reduced to its numeric token and a refused verb to its exit code. The one
thing kept is the last pane frame a wait on the pane saw (the first frame, the frame after a
resume, the quiet before a send, the answer, the idle frame after it) when that wait failed, an
outer bound cutting it included, so a smoke never fails blind: with the report directory set it
is written there as `frame-<stamp>-<tool>.txt` (owner-only, created exclusively, at most 80 rows
of 240 characters and 16 KiB, every control character but the row break and tab shown as U+FFFD),
and without one the report says none was kept.
`just harness-smoke control` runs the hang control: a `claude` shim that answers `--version` and
then hangs must read `FAIL(ready)` inside its bound, with its last frame kept, and again under an
outer bound shorter than the wait; it spends nothing and ignores every command
and login override, so it can never reach a real binary. The recipe runs one test at a time,
niced, sized by `jobs-budget`.

`just harness-smoke slim` asks what the real `claude` sends for a slim seat. It needs no login and spends nothing. A
stand-in of the API on a loopback port answers each request with one word, and the seats have an invented login in an
invented home. One session has five seats in two accounts. The two normal seats are the control: they must show the
global file, the rule, the memory, the skill and both MCP tools of their account. A `--slim` seat and a `--slim=bare`
seat must show none of these, exactly nine tools, and the text of `slim-rules.md` once. Only the `--slim=bare` seat also
lacks the project file. The fifth seat names one of the two MCP servers with `--mcp` and the skill with `--skill`. It
must show the tool of that server and the path of the skill once, and nothing else of its account. Then the session
stops, the core text changes, and the resumed `--slim` seat must show the new text. The case prints one line for each
question to a seat, never a request. `AE_HARNESS_SMOKE_STEP_SECS` bounds each step.

`just harness-smoke slim-codex` asks the real `codex` in the same steps, with one normal seat as the control. A slim Codex
seat works in its normal account, so every seat must show the global file. The control must show its skill and the tool
for subagents, and it must call both MCP servers of its account and that of its plugin. A slim seat must do none of this.
Only the seat with `--mcp` and `--skill` calls the server that it names, and only its text has the path of the skill.
The screen of Codex brings an MCP server of its own, `codex_tui`, whose tools start other tasks and talk to them. So the
stand-in first lets each seat list all its tools, and the case judges the first request and the one that brings the list.
The control must have `create_thread`, `fork_thread` and `send_message_to_thread`, and a slim seat must lack them,
whatever name the client puts before them.
The resumed `--slim` seat must keep the old core text, because Codex keeps what a conversation began with. The stand-in is
also the proxy of the client and refuses every address outside. Connected apps need a real login, so the case says
nothing about them.

Bounds. Each step has a deadline (`ready` gets three minutes while the watchdog runs: a tool that
opens on a folder-trust block, claude, is answered by the watchdog's 60 s cycle); each tool has a hard outer bound (its driver runs on its own
thread, and on expiry the run is cancelled, so an abandoned worker can start no launch, send or
resume afterwards); the whole run has a total bound after which the remaining tools read `SKIP`.
Cleanup of the private tmux server and the scratch is synchronous and is measured and reported,
not promised to be instantaneous.

Housekeeping. The work directory is one fixed canonical path under an exclusive lock, so a
vendor's trust list gains one entry, not one per run; a second run refuses while the lock stands,
and a stale lock is reported and cleared by hand, never stolen. The vendors write to their real
config: claude records the folder trust in `<config_home>/.claude.json` (ae's `auto_trust` answers
the modal) and the conversation under `<config_home>/projects/`; codex writes a rollout under
`~/.codex/sessions/`. The conversations a run leaves are NAMED in the report, never purged. Pane
text is read in memory and only decides; the report carries fixed words, versions and ids, never a
transcript, a token or a credentials path.

## Mutation testing

A green suite says the tests pass, not that they would ever go red. `just rust-mutants` is
the lane that asks. It is a LOCAL lane, never a gate and never a score. No
percentage, ratio or threshold of mutants is ever cited, reported or enforced; a result is
the list of survivors and what each one turned out to be.

**A product slice mutates its own diff before the freeze.** A slice that changes `src/`
runs the lane over exactly its COMMITTED diff, under the lane lock like the gate, and
answers every survivor in its freeze report:

```bash
git status --short                 # must print nothing: if it does, stop and commit first
base=<sha>                         # the pre-slice commit the brief records; the report names it
git merge-base --is-ancestor "$base" HEAD   # exit 0, or stop
git diff "$base" HEAD -- src > "$PWD/.local/<slice>/slice.diff"
cargo mutants --list --in-diff "$PWD/.local/<slice>/slice.diff" > "$PWD/.local/<slice>/mutants.list"
wc -l < "$PWD/.local/<slice>/mutants.list"   # the count, before the cost
just rust-mutants --in-diff "$PWD/.local/<slice>/slice.diff" -- -E 'test(/^module_name::/)'
```

`just rust-mutants` hands every argument to `cargo mutants` as the one word you typed, so a regex with a space or a `|` needs only the shell quoting you would give `cargo mutants` itself (`-F 'fn a b|fn c'`).

Run the lines one at a time and stop at a nonzero exit: a failed listing is not a count of
zero. The base is the recorded pre-slice commit, never a guess: `git merge-base main HEAD`
is a fork point, which is `HEAD` on `main` or after the slice has landed (the slice's own
diff disappears) and reaches back over earlier slices on a stacked branch, so use it only
after proving it equals the recorded commit. `mutation: nothing run (<why>)` is for a slice
whose diff really holds no mutatable `src/` code; a slice that could not be run (no
recorded base, no lane) reports an explicit verification gap instead, never a clean line.

* **Budget.** Provisional until a run on the current lane is measured, and no archived run
  measures it. The archive (September and October 2026, 54 runs, 2821 mutants) mixes scopes
  and settings: 34 runs, 1660 mutants, ran the whole suite (four or eight test threads, or
  the nextest default) and cost on average 40 s per caught mutant (median 10 s), 425 s per
  survivor (median 314 s), 3 s per unviable one, after a baseline test run of 193 to 661 s
  (median 312 s); the other 20 runs, 1161 mutants, filtered the tests to the code they
  mutated and cost 126 s per mutant on average. A survivor costs about one whole test run
  of its lane, so the cost follows the number of survivors more than the number of
  mutants. A full-suite baseline is now projected, not measured, at 55 to 60 minutes at two
  test threads on 8043 tests, so a slice filters its tests to the code it mutates with
  `-- -E` and a survivor of that filtered set is reported as such, never as final. A
  slice's provisional budget is 40 mutants, about an hour with its baseline
  run. A larger diff is cut to the code that carries the slice's logic (`-f <file>`,
  `-F <regex>`, or `--shard k/n` with `--sharding round-robin` for a spread over the diff)
  and the freeze names what was not run; the lead may raise the budget. A later shard of
  the same tree may pass `--baseline=skip` once an earlier shard's baseline passed. `-F`
  does not filter struct-field mutants (cargo-mutants 27.1): they ride along from every
  selected file, so trust the `--list` count, not the regex. `just rust-mutants` hands each
  argument to `cargo mutants` as the one word you typed, so a regex is quoted once: `-F '(a|b)'`.
* **Survivors.** Each survivor in the diff is answered in the freeze report, one line:
  killed by a test the slice added (name it), or named equivalent (say why no behaviour
  differs), or dead code (and removed), or timeout or unviable. A timeout is not a kill.
  A mutant the RSS watcher killed (`mutants.out/ae-rss-kills.log`) reads as caught but is
  memory growth, and is reported as that.
* **Added tests** come from the requirement or the invariant, never from what the code
  says (the test-oracle rule), and each is shown to fail on its mutant. Run that mutant
  alone, and only if `--list` with the same arguments selects exactly one mutant; `-F`
  cannot isolate a struct-field mutant, so for those, and whenever the count is not one,
  apply the mutant's patch (`cargo mutants --list --diff`) by hand in a throwaway scratch
  tree and run the named test there. Inspect the outcome and the test's own failure: it
  survived before the test, and the new test fails on it. A survivor is never answered by
  weakening or deleting a test.
* **Known gap.** `--in-diff` selects source mutants only: a weakened test, or a change to
  anything that shapes how tests run, is invisible to it. A slice that changes tests reads
  that diff by eye, and a slice with no `src/` change has nothing to mutate.

**A campaign is a scoped, budgeted look at code that has never been mutated.** The lead
orders it; it is not part of any slice. Scope is a fixed set of functions in three to six
files, chosen by blast radius and by the absence of earlier mutation evidence, counted with
`--list` first and sized to the wall cap (3 hours unless the lead raises it; about 100
mutants plus their baselines is the provisional size, on the same terms as the slice
budget). It runs sharded under the lane lock, one claim per shard. Every survivor is triaged
on one line in a `triage.md` beside the run as equivalent (why), test gap (where, and the
oracle that would kill it), dead code, or timeout/unviable, and a reviewer on another
provider spot-checks the equivalent claims. A test gap is closed by a fix round that adds
tests only. A product bug found on the way stops the campaign and becomes its own slice.

## Build disk

Version churn dominates what `target/` keeps. The package version is part of every ae unit's
identity (`CARGO_PKG_VERSION` is embedded in the crate), so each CalVer bump gives the lib,
the bin, both unit-test harnesses and the `it` target a fresh hash, in the clippy check tree
as well as the build tree, and neither Cargo nor rustc removes the identities of earlier
versions. Source edits also grow a version's retained incremental sessions, but only within
that version; the number of versions has no bound.

Measured on 2026-10-20 at v2026.10.97 as `du -sk` of each tree on its own, before and after
this change. The figures are independent measurements, not parts of one sum: hard links make
them overlap.

| After one gate on a fresh `target/` | before | after |
|---|---:|---:|
| whole `target/` | 3.24 GiB | 2.22 GiB |
| `debug/incremental` | 1.80 GiB | 1.61 GiB |
| `debug/deps` | 1.02 GiB | 0.75 GiB |
| each guard tree | 0.44 GiB | 0.07 to 0.08 GiB |

| Added by each further version | before | after |
|---|---:|---:|
| `debug/incremental` | 1.80 GiB | 1.61 GiB |
| `debug/deps` | 0.84 GiB | 0.59 GiB |
| each guard tree | 384 to 402 MiB | 11 to 15 MiB |

In the second table the before figures for the guard trees come from scratch trees that ran
each guard's own command with incremental compilation on; the after figures come from the
real guard tests. The main checkout's `target/` had reached 175 GB with 53 cached ae versions; how long ago it
was last cleaned was not measured, and that total also holds the release and musl trees, so
it is not only these dev identities.

What keeps each release smaller:

* **Line-table debuginfo.** `[profile.dev] debug = "line-tables-only"`; `test` inherits it
  and it applies to dependencies. Panic and test-failure backtraces keep `file:line` for ae
  and for dependencies; only the variable and type descriptions a debugger reads are gone.
  For a debugger use the opt-in profile: `cargo build --profile debugging` or
  `cargo nextest run --cargo-profile debugging`. It builds into its own `target/debugging`
  tree and no lane uses it. Do not add a `[profile.dev.package."*"]` override (it would also
  win over `debugging`) and never `debug = 0` (it loses every frame's `file:line`).
* **The two clippy guards run without incremental state.** `tests/it/doors.rs` and
  `tests/it/phase3.rs` each run a nested `cargo clippy --force-warn …` and read its JSON.
  Each owns a target directory (`target/force-warn-guard`, `target/world-read-guard`)
  because the lint arguments differ from the lane's: measured on 2026-10-20, sharing one
  directory made every switch between `-D warnings` and `--force-warn` recheck the ae package
  (about 40 s against 0.1 s when nothing changed), although the diagnostics stayed correct.
  Their incremental cache is the part nothing reuses across releases (384 to 402 MiB per guard
  per release against 11 to 15 MiB without it), so both children set `CARGO_INCREMENTAL=0`. The
  price is paid when the crate's source or version changes: the guard's clippy then rechecks
  the crate without incremental reuse. Measured on 2026-10-20 on a quiet machine, running only
  the two guard tests after touching one source file: 18.2, 19.5 and 18.9 s with it against
  9.8, 10.0 and 9.5 s without, a median of 9.4 s more per run over three paired runs (the
  two guards run side by side; a whole-gate comparison was too noisy to resolve a difference
  that small).

What this does not do by itself: these changes shrink the bytes a release leaves behind; they
do not remove old releases. `just rust-prune` does, for the checkout it is run in, from that
checkout's root, once per checkout (a worktree is its own checkout). It drops the ae
package's artifacts of every version while keeping the compiled dependencies, so the next
`just test` rebuilds only ae, in a minute or two. Measured on 2026-10-20 in a target holding
three ae versions, `cargo clean -p ae --profile dev` took 3.4 s: it removed all 30
incremental directories (6.04 GiB), every `ae-*`, `libae-*`, `it-*` and `libit-*` file in
`debug/deps` (1.95 GiB down to 0.15 GiB) and the ae units' fingerprints, and all 373
compiled-dependency files stayed.

`just rust-prune` only reports; `just rust-prune apply=yes` cleans. It runs six cleans, each
`cargo clean --locked -p ae` with `--profile dev`, `--profile release`, `--profile release
--target aarch64-apple-darwin` (where `just bundles` puts the native binary), `--profile release
--target x86_64-unknown-linux-musl`, and `--profile dev --target-dir target/force-warn-guard`
or `target/world-read-guard` for the two guard trees, after a `--dry-run --verbose` of each.
The guards come first, and a refusal exits 1 with one line naming the one that fired:

* a redirect variable (`CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR`, `CARGO_BUILD_BUILD_DIR`,
  `CARGO_BUILD_TARGET`) is set;
* `cargo metadata`, asked from the checkout, puts the target or build directory anywhere but
  `target/` (a `build.target-dir` or `build.build-dir` in a cargo config, a parent
  directory's included; cargo finds config from the working directory, not from
  `--manifest-path`, which is why the recipe judges only the tree it runs in);
* `target/` or a tree the recipe cleans is a link;
* a dry-run's stdout, the paths cargo would remove, holds a non-empty line that is not an
  absolute path (a relative one such as `../outside/x` is refused, never skipped), one that
  lies outside `target/` (outside the guard's own directory for the two guard cleans; the
  `--target` clean lists the host units under `target/release` too), has a `.` or `..`
  segment, or goes through a link;
* a dry-run's stderr, which is diagnostics and never an inventory, does not hold exactly one
  valid `Summary <n> file[s]` line (`, <size> total` after it), or claims files while stdout
  lists none. A tree with nothing to remove has an empty stdout and `Summary 0 files`, and
  passes;
* cargo itself refuses a `--dry-run` (a `target-dir` without its `CACHEDIR.TAG` is one) and
  the recipe prints cargo's message and stops;
* a process outside this run's own ancestry (the recipe shell, `just`, the invoking shell)
  has an argv naming the checkout or, when `lsof` is installed, a working directory inside
  it, which includes the other end of a pipe (`just rust-prune | tail` is refused). `ps` is
  required; without `lsof` the run says so once on stderr and judges by argv alone. A gate
  between its phases, with no child alive, cannot be seen: do not run the recipe during one.

The recipe never removes a file itself: cargo does. To reclaim the compiled dependencies too,
delete the whole `target/` of a checkout nobody is building in. `--dry-run` prints a summary
of what a cargo command would remove; add `--verbose` to list the paths.

## Releases

SemVer-compatible CalVer in `YYYY.M.N` format, with the sequence derived from matching Git
tags and reset each month.

**The whole release happens on one machine (ruled 2026-09-04).** `just release` builds both
platform bundles locally and attaches them itself, so no hosted run can hold a release up.
Prerequisites are `gh` logged in as an account with push rights and the musl cross
toolchain; both are checked in the pre-flight.

The bump is recover-or-refuse: durable backups restore version files on a handled failure;
an untrappable interruption leaves `.ae-bump-recovery`, and the next bump stops until it is
recovered with `just bump-recover`.

1. Pre-flight: clean working tree; on `main`; `gh` authenticated **and** `repos/<owner>/<repo>` reporting `permissions.push=true`; the musl cross compiler present; a usable `AE_RELEASE_HP` and `AE_RELEASE_HP_ROOT`; fetch tags, pull rebase.
2. `just check` (shellcheck + shfmt).
3. `just release-proof hp=run` proves the hp whole suite over ssh, or else the hp merge gate on a whole-green base, and the Mac boundary subset for this commit. It starts the hp run if neither hp proof holds. Its one `Release proof:` line goes into the new CHANGELOG.md entry and the notes. The Mac reuses a matching receipt or runs `just test-macos`. fmt-check, lint, fuzz-check and the doctests run again after the bump. [Release proof](#release-proof)
4. `just rust-deny` audits advisories, licenses, bans and sources (`cargo deny --locked check`). The advisory DB needs network; an offline release refuses here, before the bump. The identity recheck follows: the checkout must still be clean on the proved HEAD and tree.
5. `just bump` updates the version — `Cargo.toml` and `Cargo.lock`, which since slice Z3 are the only files that hold one — and rewrites the README and docs/index release badges. It refuses to proceed if the pre-release badge or the obsolete checkout-install prose is still standing in either file; a real build-from-source section is not what it is looking for.
6. `just bundles` builds both halves into `dist/` and proves them; a bounded smoke (`--version` and `doctor`, 10 s each) of the native binary follows.
7. `git-cliff` → `CHANGELOG.md` + release-body.
   Before the commit the release proves that only the six version paths changed.
8. Commit, tag locally, write the notes file and check every asset, push the branch, then `gh release create --target <sha>` with the three assets and the changelog section as `--notes-file`.

**Why the order is what it is.** Everything that can refuse refuses in step 1, before a
version file is written and long before a tag exists — an authenticated `gh` account is not
the same thing as one that can push here, which is why the API is asked rather than the
login trusted, and the branch is checked there rather than after five files have been
rewritten. The bundles are built in step 6, still before anything is pushed.

**The remote tag is created by the release, not pushed ahead of it.** A `git push <tag>`
that lands and a `gh release create` that then fails publishes a version with nothing behind
it: `install` resolves the latest release, finds no `SHA256SUMS`, and the install one-liner
is broken for everyone. So step 8 pushes only the branch and lets
`gh release create --target <sha>` create the tag object and the release in one call with
the assets attached. If that call fails, the remote has no tag, the local one survives, and
the retry command is printed; a re-run against an existing release uploads into it with
`--clobber`. `tests/it/gate.rs` pins the whole order and refuses a `git push` of the tag.

**What `just bundles` proves, and what it does not.** It builds `darwin-arm64` natively and
`linux-x86_64-musl` against the Homebrew cross toolchain in ONE `cargo build --release --locked --target aarch64-apple-darwin --target x86_64-unknown-linux-musl` (one jobserver, one build-directory lock, the two single-codegen-unit `ae` compiles side by side; `lto = "thin"` and `codegen-units = 1` unchanged), so the native binary is `target/aarch64-apple-darwin/release/ae` and the musl one `target/x86_64-unknown-linux-musl/release/ae`; runs `--version`
on the native half; and proves the musl half static with `llvm-readobj --program-headers`
from the pinned `llvm-tools` component (no `PT_INTERP`) plus `file`. It cannot RUN the musl
binary — a macOS kernel will not exec an ELF — so **`just rust-linux-smoke` is the musl run
proof**: it executes the core's `--version` from `./dist` in an amd64 container. No recipe
proves musl's NSS-less `getaddrinfo` lookup. `just bundle` is honest about the same gap:
it asks a native member for its `--version` and says so out loud when it degrades to a byte
search for a foreign one.

ae carries no hosted CI workflow. `.github/workflows` and `.github/actions` stay absent, and
`tests/it/gate/workflows.rs` fails the gate when either holds an entry. The merge gate is
`just test-affected` on the build hosts, and `just release` proves the release locally.

## Cross-model code review

Significant changes go through cross-model review before commit. Inside an ae session, route the
review through its visible, steward-monitored helpers:

```bash
review reviewer "Review uncommitted changes critically; return findings first."
# or: spawn reviewer --using <profile> "Review uncommitted changes critically; return findings first."
```

Outside an ae session, use the direct CLI fallback:

```bash
codex exec --sandbox read-only -o .local/cross-review.md "Review uncommitted changes critically..."
```

Or from Codex, call Claude. The point is that any meaningful diff gets a second pair of eyes from a different model architecture. See `AGENTS.md` for the full protocol.

Review invocations run **read-only** — a `--full-auto` reviewer is a tree mutator (one reverted an in-flight fix while "probing" pre-fix behavior). Reserve write access for explicitly authorized workers in isolated checkouts.

## Philosophy reminders

- ae's Rust core owns runtime behavior; the only Bash file is the policy-frozen `install`
  bootstrap.
- Config is INI-style, parsed by the core (`src/l2_model/config.rs`). Don't add TOML/YAML/JSON parsing.
- The installed runtime is an immutable matched set; checkout development additionally needs rustup and just. (Docs tooling remains optional.)
- Session state lives in `~/.ae/sessions/`. Working directories stay clean.
- No AI tool attribution in commits.
- Keep the script lean. If it's getting bloated, cut, don't add.

## Where the doctrine lives

- **`AGENTS.md`** in the repo: project-level rules.
- **`~/.claude/CLAUDE.md`** (user-level): personal preferences, cross-model review protocol, S/M/L workflow doctrine.
- **`~/.claude/skills/`**: reusable workflow recipes.

For Claude Code, `CLAUDE.md` is a symlink to `AGENTS.md` so both tools see the same rules.
