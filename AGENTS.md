# ae

Before touching a module, read its matching topic below.
Module map: [Structure](docs/reference/contract.md#structure), layer map: [Layer map](docs/reference/contract.md#layer-map).
To locate a module such as `crate::config`, run `ls src/*/config.rs`.

| When | Read first |
|---|---|
| gating or reviewing | run [The protocol](docs/gatekeeping.md#the-protocol) and [the second protocol](docs/gatekeeping.md#the-second-protocol--reviewing-a-claim-a-criterion-or-a-body-of-evidence); read an entry from [Which entry do I need?](docs/gatekeeping.md#which-entry-do-i-need) when its symptom matches |
| coordination design | [docs/design-patterns.md](docs/design-patterns.md) |
| src/l6_shell/shim.rs, helper commands | [Session helpers](docs/reference/contract.md#session-helpers) |
| src/l2_model/tool.rs, adapters, src/l3_services/run.rs, src/l3_services/launch.rs | [Agent tool capabilities](docs/reference/contract.md#agent-tool-capabilities) |
| src/l1_platform/doors.rs, src/l1_platform/transport.rs, environment reads | [Environment doors](docs/reference/contract.md#environment-doors) |
| src/l2_model/theme.rs, status formats, tmux hooks and binds | [docs/internals/theme.md](docs/internals/theme.md) |
| src/l3_services/upgrade.rs, `ae upgrade` | [docs/upgrade.md](docs/upgrade.md) |
| shell commands on macOS or Linux | [GNU vs BSD](docs/reference/contract.md#gnu-vs-bsd--check-the-command-you-are-about-to-type) |
| any src/ module; find its named owner before editing | [Key invariants](docs/reference/contract.md#key-invariants) |
| src/l2_model/config.rs, src/l2_model/meta.rs, config grammar | [Config](docs/reference/contract.md#config) |

Automation features are allowed again, but the focus stays on code quality, architecture and guardrails: a new one must earn its place by daily use.

One Rust core in one immutable versioned install, published read-only; tmux is the runtime.
Rationale and retired rules: [docs/history.md](docs/history.md). Product direction: [VISION.md](VISION.md).

## What ae is NOT

- Not a CI/CD pipeline. Use your existing workflow for that.
- Not a billing system. `ae usage` prices the agents' own transcripts at list price, offline;
  it never meters, caps or bills, and never substitutes a profile; the lead steps down.
- Not a logging system. tmux already does `capture-pane` and `pipe-pane`.
- Not a git workflow tool. It does the minimum (commit + push), nothing more.
- Not a plugin framework. Wrap `ae` in a script if you need custom behavior.

## How to work here

The loop, in order:

1. `just test-affected` is the merge gate: fmt, lint and the fuzz compile, then every unit test,
   the guard modules and the integration modules the change reaches, or the whole lane when the
   selector cannot place the change. `just test` is the whole gate, exactly `just rust-check`, and
   the hp runs it for a release unless the hp's merge gate on a whole-green base proves the tree (step 5). `just pre` is ADVISORY and never cited as the gate.
2. `just check` only when you touched `install` (shellcheck + shfmt).
3. Cross-model review before the commit, for anything significant. Route it through ae
   (`<session>/ask`, `<session>/review`, `<session>/spawn <alias>:reviewer`) — never shell
   out to another CLI, never a harness-internal subagent.
4. Commit on green, after the review findings are answered. Plain message, no trailers,
   no AI attribution of any kind.
5. `just release` runs locally on the Mac: check, `just release-proof` (the hp's whole green
   gate-receipt for this exact commit over ssh, or else the hp's merge-gate receipt for it on a whole-green
   base, plus a matching Mac subset receipt or `just test-macos`),
   rust-deny, CalVer bump, both bundles, smoke, tag, push, assets. Nothing waits on a runner.

Ship small vertical slices: commit, release and roll out standalone intermediate state or
sub-features instead of waiting for the whole feature. A slice ships when it is green, reviewed
and leaves the product coherent; the merge gate, cross-model review, the freeze protocol and every
hard rule stay mandatory.

`ae upgrade` migrates and relinks every placeable session before it moves the command link,
then prunes unreferenced versions. A publish is `$HOME`-pinned, so a checkout whose state root differs refuses `ae upgrade` before it downloads
anything. Run live upgrade probes in a sandboxed `$HOME`, never in `ae-dev`.

Other rules of the loop:

- Persistent development goes in the `ae-dev` namespace: `~/.local/bin/ae-dev`, with its own
  `~/.ae-dev` home and config, its own tmux server (`-L ae-dev`) and the checkout binary; never
  the default server or `~/.ae`. A one-shot launch probe gets a fresh private `TMUX_TMPDIR`,
  clears `TMUX` / `TMUX_PANE` and uses scratch state, so checkout `-L ae` never reaches the real
  socket: `probe=$(mktemp -d)` then
  `TMUX_TMPDIR="$probe" AE_HOME="$probe/state" CONFIG_FILE="$probe/config" env -u TMUX -u TMUX_PANE target/debug/ae …`.
  `TMUX_TMPDIR` must exist: otherwise tmux silently falls back to the real socket dir (tmux 3.7b).
- A session's look is session-scoped, and it has four writers with one job each.
  `src/l2_model/theme.rs` owns the palettes and every format. A LAUNCH writes the layout, the look facts
  and the attention SEED, and stamps each WINDOW. A RENAME rewrites the layout and the facts and
  leaves every verdict alone. The WATCHDOG owns the verdicts, refreshing them every cycle, and
  rewrites or unsets the layout only when `@ae_look_stamp` says the look has changed under it.
  The ADOPTER, any running watchdog, writes `theme::FLEET_STRIP_OPTION`, and nothing else, into
  every same-server ae session that has no live watchdog of its own. Any change to a status
  format or layout option must bump `theme::FORMAT_VERSION`, because that stamp change is the
  only thing that makes the watchdog repaint a running session's layout. Never write a global
  (`-g`) option, never `#()` in a format, and prove a look change by rendering it in `ae-dev`
  before it touches a live session. Binds are server-global, never session-scoped: on ae-owned
  servers only, launch and upgrade reassert the canonical input map, remove the stock
  right-click menus and add `xterm-ghostty:hyperlinks` once, preserving existing terminal
  features; the user's tmux is untouched.
- Workers get their own git worktree. `git worktree add <path> -b <branch> main`.
- Land a slice with `git merge --ff-only` after the worker rebases onto the main tip. Never `--no-ff`: `just release` runs `git pull --rebase` and flattens merge commits.
- One writer per file. Other agents edit this tree concurrently; coordinate before
  reverting or overwriting anything you did not change.
- No lifecycle commands against a live session you do not own — no `ae end`, `ae stop`,
  `ae rm`, no `retire` of someone else's agent. An unforced `ae stop` or `ae end` from inside a
  session asks the attached human's tmux client to confirm; never answer that prompt or pass
  `-y` / `-f` unless the human explicitly authorized it.
- Never `export HOME=… AE_HOME="$HOME/.ae"` in one statement. The shell expands
  `$HOME` before the assignment, so `AE_HOME` points at the real `~/.ae` and clobbers it.
  Use two statements, or assign both from the literal temp path.
- Port behaviour, not code. Drop features on the way rather than transliterating.
- A bug report or its triage first collects the facts listed in
  [docs/troubleshooting.md §Filing a bug](docs/troubleshooting.md#filing-a-bug).
- When the owner designates an instance coordination repository as a fallback channel, the
  orchestrator checks its open issues every five minutes while a bridge issue is open and answers
  there within the owner's authorization.

## Hard rules — never do these

- `unsafe_code` is forbid.
- No `unwrap()` / `expect()` in production code. `-D warnings` makes it fail the gate.
- No `std::process::Command` and no `clippy.toml` `disallowed-methods` world read outside the
  enumerated doors; each door is named and carries its reason. `tests/it/doors.rs` pins the exact
  per-file counts, so a new door is a review, not a diff. Inventory and counting rule:
  [Environment doors](docs/reference/contract.md#environment-doors).
- No clap, serde, anyhow, thiserror, chrono or nix. A new runtime dependency is a ruling, not a
  commit (docs/history.md §11). Carve-outs: thiserror only transitively (kasuari and
  ratatui-core, under `ae app`), never a direct dependency or an import in ae code; the #251
  owner ruling permits exact-pinned pulldown-cmark (default features off), tables +
  strikethrough only, inert output, no tui-markdown.
- No new Bash. `install` is policy-frozen, and no other bash file may be added. The one
  shell literal is the chat's pane argv `src/l5_ui/console/toggle.rs::TTY_SETUP` (termios needs libc
  or `unsafe`): not a bash file, not a door, one site. The chat's and the
  app's `!<command>` runs the human's own line, through the fixed `/bin/sh -c` outside tmux or
  the tmux server's default shell in a popup; ae authors no script text there.
- No Python anywhere in the product.
- Never write through a helper path. `>`, `>>`, `chmod`, `cp`, `sed -i` follow the
  symlink and corrupt the shared core binary. `rm -f` first. Fixtures are where this bites.
- Pass a helper message as one single-quoted shell argument, and write a literal single quote
  as `'\''`: double quotes still expand `$`, backticks and `$(…)`.
- Never `tmux send-keys` by hand. Deliver through the helpers: they own the literal
  send, the busy/dead-pane refusal, and the submit verification.
- No `--force`, `--no-verify` or `-f` to get past a check. Fix the cause.
- No secrets in tracked files. `$ENV_VAR` placeholders only.
- A parser of hostile persisted state gets cargo-fuzz before it cuts over. Session
  meta, journals, archives and anything hand-editable are hostile input. The lane is
  `just rust-fuzz`; its targets, seeds and pending parsers are in `fuzz/README.md`.

## Toolchain pins

`rust-toolchain.toml` and the justfile `*_VERSION` values are the single sources of exact pins,
not channels, so CI, laptop and agent sandbox use the same compiler
([docs/development.md](docs/development.md#pinned-versions)). The fuzz compiler is a separate
exact nightly, only in the justfile `FUZZ_TOOLCHAIN`: there is no `fuzz/rust-toolchain.toml`,
the lane passes `cargo +<pin>`, and the product compiler does not move.
tmux floor `3.4`: a launch and the picker refuse below it; `list`, `version`, `doctor` and
`upgrade` do not (`src/l1_platform/tmux_floor.rs`).

`--locked` on every graph-consuming lane: `cargo deny --locked check` (global option),
`cargo mutants --cargo-arg=--locked` (no native flag); `cargo fmt` is exempt.

## Lanes

Every recipe: [docs/development.md](docs/development.md#lane-reference). These carry a rule:

| Recipe | What it is |
|---|---|
| any recipe that compiles or runs the workspace | agents never build on the MacBook: build on the hp or m2. The MacBook backs this rule with the marker file `<main checkout>/.local/build-host-refuse`. With it, every such recipe except `install` refuses on a Mac with an internal battery before any cargo call. Without the marker nothing refuses, so a public user is never stopped. The bash lane, fmt, `lane-lock` and `rust-prune` stay allowed. The owner admits three entries there in part (D57, `BUILD_HOST_ADMIT`): `test-macos` and its nested lane on the committed Mac subset only, and `release-proof cluster=` or `cluster-check=` under a held lane claim. `AE_ALLOW_MACBOOK_BUILD=1` is a human-only override. Agents never set it and never remove the marker. [Build hosts](docs/development.md#build-hosts) |
| `just test` / `just rust-check` | the gate: `_build-host` (the opted-in MacBook refusal), then `rust-fmt-check` + `rust-lint` + `rust-fuzz-check` + `rust-test` (nextest and doctests: nextest does not run doctests). After a complete nextest run with one to three plain test failures, the lane repeats only those tests at once, each three times alone; all must pass. `just test-macos` does the same. A timeout, an abort, a failure that leaked, a fourth failure, `test-affected` and every filtered run are never repeated ([Repeats](docs/development.md#repeats-of-failed-tests)) |
| `just test-affected [base=<ref>] [print=yes]` | the merge gate (M1, one hop): fmt-check, lint and fuzz-check, then every unit test, the `doors`, `floor` and `gate` guards and the integration modules the change reaches (doctests when `src/` changed, `just check` when `install` changed), or the whole lane when the selector cannot place the change. Each subset prints `not selected: <N> of <M>`, the M1 gap that a whole hp run backs (the release's, or the nightly one under a merge-gate proof). Clean committed tree; a green run writes the merge-gate receipt `merge-<tree hash>` (never the whole receipt); `print=yes` previews: it runs no test but may compile the selector, so run it inside a lane claim or at low load ([docs/development.md](docs/development.md#the-merge-gate)) |
| the gate-receipt | a whole green `just test` that started on a clean committed tree and ended on the same HEAD and tree, still clean, writes `<main checkout>/.local/gate-receipts/<tree hash>`. A run that repeated tests names them (`version=2`). A green `just test-affected` under the same conditions writes `merge-<tree hash>` beside it (HEAD, tree, merge-base, verdict, counts). The hp's whole receipt, or its merge-gate receipt on a whole-green base, is what a release proves ([docs/development.md](docs/development.md#the-gate-receipt)) |
| `just release-proof` / `just test-macos` | `release-proof` proves the hp's whole-suite receipt for this clean HEAD over ssh (`AE_RELEASE_HP`, `AE_RELEASE_HP_ROOT`), tried first. Only when the hp has none: the hp's merge-gate receipt for this tree, measured from the newest whole-green ancestor (at most 24 h old, at most one canonical release bump between, no merge), with one `Release proof:` gap line that the release writes into the new CHANGELOG.md entry and the notes. With `cluster=<job>:<uid>` (off until `CLUSTER_PROOF` is on) the Linux half is one Kubernetes Job read live and judged by the tree's own verifier instead, never the hp; `cluster-check=` prints that evidence only. It reuses a matching Mac subset receipt up to 24 h old or runs `test-macos`. Repeated tests of either machine are named in the hp whole proof line and so in the notes; a run with repeats is never the whole-green base of a merge-gate proof, and neither that proof nor the cluster proof takes a Mac subset with repeats. The `gate::macos_subset` guard keeps `.config/macos-subset` complete. fmt-check, lint, fuzz-check, doctests, deny, the six-path bump proof and the 10 s smoke remain required. `AE_RELEASE_HP=local` is a human-only override. Agents never set it. [Release proof](docs/development.md#release-proof) |
| `just pre` | ADVISORY, NOT the gate, never cited as it: `rust-fmt-check` + `rust-lint` + the unit tests + the guard tests of `just guards`, through the lane's filtered arm. No doctests, no fuzz compile, no retries; `just test` stays exact |
| `just guards` | ADVISORY, NOT the gate, never cited as it: `rust-fmt-check` + the `doors`, `floor` and `gate` guard modules of `tests/it` + the whole-tree source censuses outside them (`GUARD_TESTS`: every `tests/it` test that reads a tree of source files or a seed corpus, which `every_census_test_runs_in_just_guards` derives from the source; the unit census `sc_147_*` in `src/l2_model/events.rs` runs in `just pre` only), no unit tests. On a shared host it takes a lane claim like any multi-file filter. Run it before the first whole-lane gate of a slice that touched the justfile, `fuzz/`, `.config/macos-subset` or a `tests/it` module list |
| `just lane-lock claim <name> [secs]` / `release <name>` / `cancel-wait <name>` / `status` | one gate per machine, locked in the main checkout's `.local/locks/gate` (also from a linked worktree). `release` refuses any other owner and never steals or clears a stale lock; `status` reports one and exits 1 while held. `cancel-wait` stops only a claim of that name that is still waiting and that this machine recorded (pid and start identity), never a holder, and refuses on any doubt: use it instead of stopping a computed pid set. `claim <name> <secs>` with secs above 0 queues by ticket, first come, first served across worktrees, so no hand-written `next` is needed (one written by hand still outranks the queue); a won claim prints the `export AE_LANE_CLAIM=<name>` line to bind runs to it. `claim` and `just release` refuse before any effect below the `AE_LANE_MIN_FREE_GIB` floor (whole GiB, default 20, on the checkout and cargo volumes; `claim` also on the shared lock volume); `AE_LANE_MIN_FREE_GIB=0` turns it off and is for a human or a test fixture, never an agent without a ruling. `claim` and `release` print the package temperature and throttle count, and a claim cools before it takes a free gate: it waits, at most 10 min, while the package reads above `AE_LANE_MAX_TEMP_C` (whole degrees, default 75, `0` turns the wait off; unknown never waits) (docs/development.md, "The lane lock") |
| `just rust-mutants` | A product slice runs it `--in-diff` over its own diff before freeze and answers every survivor in the freeze report (test added, or named equivalent). Budget bounded, local; no percentage is ever cited or gated (docs/development.md §Mutation testing). `rust-cov` reports and never gates |
| `just rust-fuzz target=<name> secs=60` / `rust-fuzz-all secs=60` | human-run cargo-fuzz over the hostile parsers on the exact nightly; it reports, and CI never runs it (`fuzz/README.md`) |
| `just rust-deny` / `rust-vet` | supply chain. The TLS graph is exempted, not audited (docs/history.md §11) |
| `just rust-prune` / `rust-prune apply=yes` | stale `ae` build output of this checkout only; the default is a report that removes nothing. Never during a gate (`docs/development.md`) |
| `just rust-linux` / `rust-linux-26` / `rust-linux-smoke` / `harness-smoke [control]` | on demand only, never reached by `just test`, `just pre` or `just release`. `harness-smoke` runs a few short turns against the real harness binaries and logins and is never in the gate, CI or mutants; `control` uses a hang shim and spends nothing |
