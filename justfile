set dotenv-load
set positional-arguments

CI := env("CI", "false")
GIT_REMOTE := env("GIT_REMOTE", "origin")
default_branch := "main"

# ── Development ──────────────────────────────────────────────────────

# Run all quality checks
check: lint format-check

# THE SUBJECT IS THE BASH THAT STILL EXISTS, and after slice Z4 that is ONE file.
# The bash suites are retired into `tests/it` and the contrib sidecars' runners
# went with the sidecars, so what is left to lint is `install` — the bootstrap
# that has to run before there is a core to run.
#
# `< /dev/null` IS THE FIX FOR #67, not tidiness. shellcheck reads stdin when fd
# 0 is open, and an agent harness hands its tool calls a UNIX SOCKET. If that
# socket's peer has not closed by the time the read happens, it never returns
# EOF and the process blocks FOREVER at 0.0% CPU — wedges observed at 4h40m,
# 8h40m, 16h52m and 18h33m beside successful runs of the same command, with
# nothing in between: a race on the peer's close, not slowness. Every input is
# already named on the argv, so this costs nothing and removes the race.
# Reproduce on demand with a fifo no one ever closes; a plain rerun passes by
# luck most of the time. `tests/it/gate.rs` pins the redirect structurally,
# because it reads like line-noise to the next person tidying the recipe.

# Enforce the linter pin. Kept OUT of `lint` deliberately: the #67 gate requires the
# lint recipe to contain exactly ONE `shellcheck` token, so that the `< /dev/null` on
# that line provably protects the invocation's stdin. A version probe inside the body
# would be a second token and would defeat the check that exists to stop the wedge.
_shellcheck-pin:
    #!/usr/bin/env bash
    set -euo pipefail
    want="0.11.0"
    # AVAILABILITY BEFORE VERSION. Under `set -e` with pipefail, probing the version of a
    # binary that is not installed aborts this recipe at rc 127 with the probe's stderr
    # already redirected, so `just` prints an exit code and NONE of the guidance below —
    # exactly the fresh machine that needs it most. Ask whether the tool exists first, and
    # let a probe that runs but prints nothing recognisable fall through to the same
    # message instead of killing the shell.
    if command -v shellcheck >/dev/null 2>&1; then
        have="$(shellcheck --version 2>/dev/null | awk '/^version:/ {print $2}' || true)"
    else
        have=""
    fi
    if [ "${have:-}" != "$want" ]; then
        echo "Error: the bash lint lane is pinned to shellcheck $want, found ${have:-no shellcheck on PATH}" >&2
        echo "       Its finding set moves between releases, so an unpinned linter is a gate" >&2
        echo "       that changes without a commit. Install $want (macOS: brew install shellcheck)" >&2
        echo "       and confirm with: shellcheck --version" >&2
        exit 1
    fi

# `exec` (#342): dash keeps the one command of `sh -cu` as its child, so without it a TERM from
# `just` ends only dash and leaves shellcheck running. `format-check` execs shfmt for the same reason.
# Lint with shellcheck.
# SEVERITY FLOOR: warning and error are the gate; everything BELOW warning — info and
# style — is advisory and is NOT enforced. State it plainly: a green run here does NOT
# mean the raw linter reports nothing. The SC2016 and SC2329 sites carry their own reasoned comments
# instead. Full rationale: docs/development.md.
lint: _shellcheck-pin
    exec shellcheck --severity=warning -x install < /dev/null

# `< /dev/null` here is insurance, not a fix: shfmt reads stdin only when given
# no paths, and it is given two. Deliberately NOT pinned by a test — pinning
# insurance as contract makes the next reader treat it as load-bearing.

# Check formatting (shfmt, diff mode)
format-check:
    exec shfmt -d -i 4 -ci install < /dev/null

# Auto-format
format:
    shfmt -w -i 4 -ci install

# ── Build hosts ──────────────────────────────────────────────────────

# A MACBOOK THAT OPTED IN NEVER BUILDS ae; the hp and m2 do (docs/development.md, "Build hosts").
# Releases and whole gates that ran on the MacBook filled `target/` there until the disk was full.
# That is a preference of ae's own development, not a rule for users, so the guard refuses only
# when both of these hold:
#
# 1. The main checkout holds the marker file `.local/build-host-refuse`: this machine's opt-in.
#    The main checkout comes from `git rev-parse --git-common-dir`, as the lane lock finds it, so
#    a linked worktree meets the marker of its main checkout. `CDPATH` is unset for that `cd`:
#    an exported one would redirect the relative `.git` or print a second path. Without a
#    readable marker nothing refuses, so a public user who builds from source on a MacBook is
#    never stopped.
# 2. `pmset -g batt` names `InternalBattery`: the Mac has an internal battery, so it is a
#    MacBook. A Mac mini (m2) answers with the power source line only. Nothing else matches, so a
#    UPS does not refuse either, and Linux has no `pmset`.
#
# ANY DOUBT DOES NOT REFUSE: no repository, a common dir that is not `<checkout>/.git`, no marker
# file or an unreadable one, no `pmset`, a failed one or any other answer lets the recipe run, so
# the hp, m2 and CI never break.
#
# Every recipe that compiles or runs the workspace names `_build-host` as its first dependency,
# or has such a recipe first, or only calls such recipes through `just`: `just` runs dependencies
# first and in order, so the refusal comes before any cargo call. `release` opens with the same
# text as its first command instead, because release specs read its header line exactly. The three
# recipes the owner admits on the MacBook in part open with `BUILD_HOST_ADMIT` instead (below).
# `install` is the one exception: it builds one release binary, and it never refuses, so whoever
# builds ae from source installs it on any machine.
# `tests/it/gate/build_host.rs` derives that set from this file and pins it.
# `AE_ALLOW_MACBOOK_BUILD=1` is the human-only override; agents never set it.
BUILD_HOST := '''
    if [ "${AE_ALLOW_MACBOOK_BUILD:-}" != 1 ] \
        && build_common="$(git rev-parse --git-common-dir 2>/dev/null </dev/null)" \
        && build_common="$(unset CDPATH; cd -P -- "$build_common" 2>/dev/null && pwd -P)" \
        && [ "${build_common##*/}" = .git ] \
        && build_marker="${build_common%/.git}/.local/build-host-refuse" \
        && [ -f "$build_marker" ] && [ -r "$build_marker" ] \
        && batt="$(pmset -g batt 2>/dev/null </dev/null)"; then
        case "$batt" in
            *InternalBattery*)
                printf "build-host: refused: this Mac has an internal battery (a MacBook), and %s is this machine's opt-in to refuse ae builds: run this on the hp or m2, or remove that file to opt this machine out; AE_ALLOW_MACBOOK_BUILD=1 is the human-only override\n" "$build_marker" >&2
                exit 1
                ;;
        esac
    fi
'''

[no-exit-message]
_build-host:
    #!/bin/sh
    {{ BUILD_HOST }}

# THE MACBOOK ADMISSION (owner ruling D57). `test-macos`, `_tmux-isolated` and `release-proof`
# open with this text instead of naming `_build-host`. It defines `build_host_guard`, which is the
# `BUILD_HOST` text itself, and runs it once in a subshell: where the guard would refuse,
# `build_host_marked` is `yes`. Everywhere else the three recipes run exactly as before. On the
# marked MacBook each admits only what the owner allowed there and refuses everything else with
# `build_host_refuse <why>`, which prints why and then the guard's own refusal:
#
# - `test-macos` (also with `print=yes`) runs only the Mac subset HEAD commits: the working
#   `.config/macos-subset` must hold the committed bytes (`subset_committed`), and `print=yes`
#   prints the filterset without `cargo nextest list`, which compiles outside the sized lane.
# - `_tmux-isolated` admits lane `test` with exactly `-E` and that committed subset's filterset,
#   compared by content.
# - `release-proof` admits only `cluster=` and `cluster-check=`, and only for a caller that holds
#   the lane claim it names in AE_LANE_CLAIM; the verifier build runs `nice -n 10`, sized.
#
# `tests/it/gate/build_host.rs` pins the three names and that this text is `BUILD_HOST` in a function.
BUILD_HOST_ADMIT := "build_host_guard() {\n" + BUILD_HOST + "}\n" + '''
    build_host_marked=no
    if ! (build_host_guard) 2>/dev/null; then build_host_marked=yes; fi
    build_host_refuse() {
        echo "build-host: $*" >&2
        build_host_guard
        exit 1
    }
'''

# ── Testing ──────────────────────────────────────────────────────────

# THE GATE, and it is one command. Slice Z4 retired the bash suites into
# `tests/it` and the contrib sidecars moved into the core, so ae's whole test
# surface is Rust: `just rust-check` is format, lint and every test together.
#
# Minutes, not the half hour the serial bash integration suite cost. There is no
# inner-loop/gate split any more because there is nothing left to narrow — the
# fast lane and the gate are the same command, which is the point.

# Run all tests — THE GATE
test: rust-check

# THE GUARD FILTER: the one nextest term that `just pre` and `just guards` share, so they cannot
# disagree. It selects the guard modules of the integration target, `doors` (capability
# boundary), `floor` (tmux floor boundary) and `gate` (justfile/install hazards, fuzz target
# lists, the Mac subset manifest), plus the whole-tree source censuses that live in feature
# modules: every integration test that reads a tree of source files or a seed corpus rather than
# one named file (the shared source view, a module family, a directory under `src/`, `tests/` or
# `fuzz/`), because one new or changed file anywhere in that tree turns it red. A unit-test census
# of `src/` is outside `just guards` (it runs `--test it`) and runs in `just pre`. The module list is `GUARD_MODULES`, one space
# between names: this filter and the guard check of `test-affected` derive from it. `GUARDS` in
# tests/it/gate/affected.rs is the one copy. `the_guards_recipe_runs_the_shared_guard_filter` in
# tests/it/gate.rs pins that copy equal to `GUARD_MODULES`, the resolved filter and that both
# recipes read it. A new guard module goes into `GUARD_MODULES` and `GUARDS`; the selector specs
# under tests/it/gate/affected also spell the names out. The census tests outside those modules
# are `GUARD_TESTS`, exact names sorted one space apart. `every_census_test_runs_in_just_guards`
# in tests/it/gate/census_spec.rs derives the census tests from the source and fails, naming each,
# for one that is in neither list; it also refuses an entry that is no census, except a compiler
# census that it names (`COMPILER_CENSUSES`). A new census test goes into `GUARD_TESTS` in the
# commit that adds it.
GUARD_MODULES := "doors floor gate"
GUARD_TESTS := "aeinstance_p1_spec::every_self_invocation_reference_has_a_reviewed_census_row app_family_spec::a_needle_in_a_base_sibling_is_outside_the_family app_family_spec::a_needle_in_every_extracted_child_is_found_for_each_call app_family_spec::a_needle_in_the_retained_parent_is_found_for_each_call app_family_spec::an_unrecognised_cfg_or_cfg_attr_fails_the_classification_so_the_family_is_refused app_family_spec::every_row_path_resolves_from_a_registered_name app_family_spec::the_app_family_builds_no_live_seat_facts app_family_spec::the_base_siblings_are_exactly_the_23_the_parent_registers board_stream_spec::record_or_verify_seed_goldens cli::no_test_file_rolls_its_own_scratch_root console_input_spec::the_fixed_shell_literal_is_present_and_the_opened_pane_uses_it copilot_spec::no_new_agent_and_no_foreign_auth_store copilot_spec::the_parser_has_a_fuzz_target_with_tracked_seeds copilot_spec::the_watchdog_neither_fetches_nor_feeds_copilot fixtures::the_fixture_corpus_is_exactly_the_named_set fleet_read_spec::r4_world_clock_read_positions_and_observation_order_stay_explicit goquota_spec::watchdog_refresh_is_gated_on_quota_aware_and_is_single_flight menu::cell_clipping_runs_through_the_one_cutter o8snap_spec::verbatim_append_has_exactly_one_product_caller_in_request_repair phase2::criterion_14_the_named_read_functions_appear_only_where_they_should phase2::the_scan_reaches_the_app_registrations_after_its_spec_block phase3::criterion_3_the_places_this_crate_can_read_the_world_are_the_inventoried_ones quota::the_quota_surface_cannot_pair_a_level_with_an_observation_it_did_not_judge quota_muse_spec::observers_settings_watchdog_and_reseat_never_name_the_paid_muse_leg quota_muse_spec::the_only_paid_muse_caller_is_inside_the_cli_run_path quota_pace_history_spec::no_decision_path_reads_quota_history redact_spec::tracked_redactor_seeds_replay_with_valid_spans_and_preserved_outside_text restore::only_the_restore_loop_starts_a_guarded_launch restore::only_the_watchdog_cycle_writes_the_beat safeend_spec::every_proposed_end_keeps_the_conversations safeend_spec::every_reviewed_row_still_covers_a_text sanitize::no_rendered_site_prints_a_record_field_unprojected shape::only_shape_asks_the_os_where_this_binary_is teamst2_spec::teams_module_source_invariants_and_public_hygiene teamst3_spec::teams_t3_source_invariants_and_tracked_ordering teamst4_spec::teams_t4_source_invariants telegram::the_bridge_writes_to_no_log_of_its_own telegram::the_locked_agent_has_exactly_one_construction_site toolversion_spec::a_tool_no_fixture_names_has_no_measured_release toolversion_spec::the_measured_release_of_each_tool_is_the_newest_its_fixture_names_prove"
GUARD_FILTER := "binary(it) & (test(/^(" + replace(GUARD_MODULES, " ", "|") + ")::/) | test(/^(" + replace(GUARD_TESTS, " ", "|") + ")$/))"

# ADVISORY pre-check, NOT the gate and never citable as it: a red gate costs
# minutes to learn that a format, lint or guard check failed, and this learns
# the same three in a fraction of that. It is `rust-fmt-check` + `rust-lint` + the
# unit tests (library and bin) + the guard tests of `GUARD_FILTER`. A green `just pre`
# says nothing about the rest of `tests/it`, the fuzz compile or the doctests; only
# `just test` does. No retries. `-E` is nextest's filterset; the lane skips doctests
# for a filtered run.

# Advisory fast pre-check (fmt + clippy + unit + guard tests). NOT THE GATE
pre: _build-host rust-fmt-check rust-lint _pre-test

_pre-test:
    exec just _tmux-isolated test -E 'kind(lib) | kind(bin) | ({{ GUARD_FILTER }})'

# ADVISORY guard run, NOT the gate and never citable as it: `rust-fmt-check` and the guard
# tests of `GUARD_FILTER`, with no unit tests, lint, doctests, fuzz compile or retries. A
# missing registration then fails in minutes, not after a whole lane. `--test it` builds the
# integration target alone, so cargo skips the lib and bin unit-test harnesses. It does not
# change the selection.

# Advisory guard tests (fmt check + GUARD_FILTER only). NOT THE GATE
guards: _build-host rust-fmt-check
    exec just _tmux-isolated test --test it -E '{{ GUARD_FILTER }}'

# THE MAC BOUNDARY SUBSET, what a release runs on the Mac while the hp runs the whole suite
# (`just release-proof`, docs/development.md "Release proof"): every unit test, plus the
# integration modules and the exact tests `.config/macos-subset` names. Those are the tests
# that touch what differs on a Mac: OS conditionals, the process table, real tmux clients,
# justfile recipes, fsync, the clipboard and archive tools. The guard
# `tests/it/gate/macos_subset.rs` derives that boundary from the source and refuses a
# manifest that misses part of it. This recipe only reads the manifest, refuses a malformed
# line, and renders the same nextest filterset the guard renders. The lane runs nextest only.
# A whole green subset on a steady, clean Mac checkout writes its own receipt. `print=yes`
# prints the filterset and the selected tests and runs nothing. On a MacBook that refuses builds
# (`BUILD_HOST_ADMIT`) the manifest is HEAD's committed one, and `print=yes` prints the filterset
# only.

# Run the Mac boundary subset (`.config/macos-subset`); print=yes only prints it
test-macos *args:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ BUILD_HOST_ADMIT }}
    {{ NEST }}
    print=no
    for arg in "$@"; do
        case "$arg" in
            print=yes) print=yes ;;
            *) echo "usage: just test-macos [print=yes]" >&2; exit 2 ;;
        esac
    done
    {{ SUBSET }}
    if [[ "$build_host_marked" == yes ]]; then
        subset_committed || build_host_refuse "test-macos on this MacBook runs only the Mac subset HEAD commits: $subset_why"
    fi
    {{ RECEIPT }}
    {{ RECEIPT_INVENTORY }}
    {{ PROOF }}
    {{ MAC_RECEIPT }}
    if [[ "$print" == no ]]; then
        mac_receipt_start "{{ RUN_START }}" || true
    fi
    if [[ "$build_host_marked" == no ]]; then
        subset_render .config/macos-subset || { echo "test-macos: refused: $subset_why" >&2; exit 1; }
        subset_lane
    fi
    if [[ "$print" == yes ]]; then
        printf '%s\n' "$subset_run"
        if [[ "$build_host_marked" == yes ]]; then exit 0; fi
        cargo nextest list --locked --all-features --message-format oneline -E "$subset_run"
        exit 0
    fi
    echo "test-macos: $subset_run" >&2
    # The lane's timings row (`TIMINGS`) names this caller and the subset kind.
    export AE_TIMINGS_RECIPE=test-macos AE_TIMINGS_KIND=subset
    # The lane `test-subset` is `test` that may repeat up to three failed tests (`REPEAT`).
    nest just _tmux-isolated test-subset -E "$subset_run"
    receipt_repeats_up "{{ REPEAT_RECORD }}" "{{ REPEAT_CALLER }}"
    if [[ -z "$mac_start_facts" ]] || ! mac_receipt_write "{{ REPEAT_RECORD }}"; then
        receipt_note "not written: $receipt_why"
    fi

# THE NESTED STEP (#340). just passes a TERM only to the recipe shell it started, and a shell that a
# signal ends leaves its foreground child running: a nested just, or the supervisor in `detached`,
# then went on alone with its cargo. `nest <command...>` runs one step as this shell's child and
# waits for it. A trap records the first INT, TERM or HUP and sends TERM to the child on every one;
# the wait is re-entered while the child lives, so the step always ends before this shell does.
# After a signal the result is 128 + the first signal, even when the child exits 0, and every later
# `nest` in the same shell refuses to start (a stopped gate starts no further leg). The traps live
# only while a step runs. Bash 3.2 syntax on purpose: `release-proof` has no bash floor.
#
# `nest_capture <var> <command...>` is `var=$(command...)` for a long step (#345). A command
# substitution is a subshell that the shell waits for outside any trap, so a TERM ends the shell
# and leaves the step running; a `nest` inside it is out of reach, because just signals only the
# recipe shell. Here the step is nest's child with its stdout in a temporary file under TMPDIR,
# which `$(<file)` reads back with the same trailing-newline rule as `$( )`. The text is data,
# never a printf format. The file is removed on every return, and the status is nest's, unchanged.
NEST := '''
    nest_signal=0
    nest_child=""
    nest_on() {
        ((nest_signal)) || nest_signal=$1
        [[ -z "$nest_child" ]] || kill -TERM "$nest_child" 2>/dev/null || true
    }
    nest() {
        local status
        ((nest_signal == 0)) || return $((128 + nest_signal))
        trap 'nest_on 2' INT
        trap 'nest_on 15' TERM
        trap 'nest_on 1' HUP
        "$@" 0<&0 &
        nest_child=$!
        ((nest_signal == 0)) || kill -TERM "$nest_child" 2>/dev/null || true
        while :; do
            status=0
            wait "$nest_child" || status=$?
            kill -0 "$nest_child" 2>/dev/null || break
        done
        nest_child=""
        trap - INT TERM HUP
        ((nest_signal == 0)) || return $((128 + nest_signal))
        return "$status"
    }
    nest_capture() {
        local nest_var=$1 nest_out nest_status=0
        shift
        nest_out="$(mktemp "${TMPDIR:-/tmp}/nest-capture.XXXXXX")" || return 1
        nest "$@" >"$nest_out" || nest_status=$?
        printf -v "$nest_var" '%s' "$(<"$nest_out")"
        rm -f "$nest_out"
        return "$nest_status"
    }
'''

# THE DISK FLOOR of `release` and `lane-lock claim`. A full disk (errno 28 in target/debug/deps)
# once stopped a release after its claim and left a suspect lock, so both refuse BEFORE any
# effect when a volume they are about to fill is short of space. `disk_floor <recipe> [path]`
# checks the volume of the checkout's toplevel, of the optional extra path (a claim passes the
# shared `.local/locks` of the MAIN checkout, which a linked worktree may not share a mount with)
# and of the cargo `target_directory` and `build_directory` that `cargo metadata --no-deps
# --locked` reports (so CARGO_TARGET_DIR, CARGO_BUILD_TARGET_DIR and the `build.target-dir` and
# `build.build-dir` config keys count, as they do for cargo), each volume once. Both directory
# fields are read STRUCTURALLY, as the top-level keys of the one JSON object: a string of the same
# name inside a package or the `metadata` tables never counts, and cargo emits those after its own
# directories. The pinned toolchain's cargo emits both fields, so a missing one refuses. The floor
# is AE_LANE_MIN_FREE_GIB whole GiB, default 20; 0 turns the check off before any df or cargo
# call; anything else but whole GiB refuses with exit 2. A refusal exits 1 and names the volume,
# its free space and the floor. Anything it cannot read refuses too (fail closed): cargo
# metadata, a path with a backslash, a df line it cannot parse. df is parsed by the first `size
# used available capacity` run, so a filesystem or mount point with spaces parses; a path that
# does not exist yet is probed through its nearest existing ancestor and never created. Bash 3.2
# safe.
DISKFREE := '''
    disk_floor() {
        local who="$1" floor="${AE_LANE_MIN_FREE_GIB:-20}" top meta fields key path probe row avail mount say dup i
        local -a paths mounts=()
        shift
        if [[ ! "$floor" =~ ^(0|[1-9][0-9]{0,5})$ ]]; then
            echo "$who: refused: AE_LANE_MIN_FREE_GIB is whole GiB without a leading zero (0 turns the floor off), got '$floor'" >&2
            exit 2
        fi
        ((floor > 0)) || return 0
        top="$(git rev-parse --show-toplevel 2>/dev/null)" && top="$(cd -P "$top" && pwd -P)" || {
            echo "$who: refused: not inside a git checkout, so the volume to check is unknown" >&2
            exit 1
        }
        meta="$(cargo metadata --no-deps --locked --offline --format-version 1 --manifest-path "$top/Cargo.toml" 2>/dev/null)" || {
            echo "$who: refused: cargo metadata failed, so the build volume is unknown (AE_LANE_MIN_FREE_GIB=0 turns the floor off)" >&2
            exit 1
        }
        # The top-level string fields of the one JSON object: depth 1, a key then a string value.
        fields="$(printf '%s\n' "$meta" | awk '
            {
                n = length($0)
                for (i = 1; i <= n; i++) {
                    c = substr($0, i, 1)
                    if (instr) {
                        if (esc) { buf = buf c; esc = 0 }
                        else if (c == "\\") { buf = buf c; esc = 1 }
                        else if (c == "\"") {
                            instr = 0
                            if (depth == 1) {
                                if (st == 0) { key = buf; st = 1 }
                                else if (st == 2) { val[key] = buf; st = 0 }
                            }
                        } else buf = buf c
                        continue
                    }
                    if (c == "\"") { instr = 1; buf = ""; continue }
                    if (c == "{" || c == "[") { if (depth == 1 && st == 2) st = 3; depth++; continue }
                    if (c == "}" || c == "]") { depth--; if (depth == 1 && st == 3) st = 0; continue }
                    if (c == ":" && depth == 1 && st == 1) { st = 2; continue }
                    if (c == "," && depth == 1 && st == 2) { st = 0; continue }
                }
            }
            END {
                if (depth == 0 && !instr && ("target_directory" in val) && ("build_directory" in val)) {
                    print "target_directory\t" val["target_directory"]
                    print "build_directory\t" val["build_directory"]
                }
            }')" || fields=""
        paths=("$top" "$@")
        for key in target_directory build_directory; do
            path="$(printf '%s\n' "$fields" | awk -F '\t' -v k="$key" '$1 == k { print substr($0, length(k) + 2); exit }')"
            if [[ -z "$path" ]]; then
                echo "$who: refused: cargo metadata names no top-level $key, so the build volume is unknown" >&2
                exit 1
            fi
            if [[ "$path" != /* || "$path" == *\\* ]]; then
                echo "$who: refused: cargo's $key is not a plain absolute path: $path" >&2
                exit 1
            fi
            paths+=("$path")
        done
        for path in "${paths[@]}"; do
            probe="$path"
            while [[ -n "$probe" && ! -e "$probe" ]]; do probe="${probe%/*}"; done
            [[ -n "$probe" ]] || probe=/
            row="$(env LC_ALL=C df -Pk "$probe" 2>/dev/null | awk 'NR == 2 { if (match($0, /[0-9]+ +[0-9]+ +[0-9]+ +([0-9]+%|-) +/)) { split(substr($0, RSTART, RLENGTH), f, / +/); print f[3] "\t" substr($0, RSTART + RLENGTH) } }')" || row=""
            avail="${row%%$'\t'*}"
            mount="${row#*$'\t'}"
            if [[ -z "$row" || ! "$avail" =~ ^[0-9]+$ || -z "$mount" ]]; then
                echo "$who: refused: df could not read the volume of $path (probed $probe)" >&2
                exit 1
            fi
            dup=0
            for ((i = 0; i < ${#mounts[@]}; i++)); do
                [[ "${mounts[i]}" != "$mount" ]] || dup=1
            done
            ((dup == 0)) || continue
            mounts+=("$mount")
            if ((avail < floor * 1048576)); then
                say="$((avail / 1048576)).$((avail % 1048576 * 10 / 1048576))"
                echo "$who: refused: $mount has $say GiB free, below the $floor GiB floor (AE_LANE_MIN_FREE_GIB); checked for $path" >&2
                exit 1
            fi
        done
    }
'''

# THE GATE SUPERVISOR (#340, #149), the perl text `detached` runs and `lane-lock release` checks
# with. `run <command...>`: cargo runs in a session of its own with no controlling terminal (#149);
# this process supervises its group G, records the run in `<main checkout>/.local/locks/groups/`
# before cargo can exist under the claim it serves (AE_LANE_CLAIM, else the worktree binding,
# #343), and does not end while a process of the run is left. `check <dir>
# <owner line>`: the release census of every entry. The registry grammar, the census and the
# residual are in docs/development.md ("The gate process registry"). No single quote may appear
# in this text: the recipes pass it inside one.
REAP := '''
    use strict;
    use warnings;
    use POSIX qw(:sys_wait_h :signal_h setsid);
    use Time::HiRes qw(sleep time);
    use File::Path qw(make_path);
    my %signum = (INT => 2, TERM => 15, HUP => 1);
    my $mode = shift @ARGV // "";
    # The census seam: one ps read of the whole table, C locale. A row is pid, ppid, pgid and the
    # five lstart words; anything else, or a ps that fails, is a failed census (undef).
    sub census {
        local $ENV{LC_ALL} = "C";
        open(my $ps, "-|", "ps", "-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "lstart=") or return undef;
        my (%row, $bad);
        while (my $line = <$ps>) {
            my @f = split " ", $line;
            if (@f != 8 || "@f[0..2]" !~ /^[0-9]+ [0-9]+ [0-9]+$/) { $bad = 1; next }
            (my $id = join("", @f[3..7])) =~ s/[^A-Za-z0-9]//g;
            $row{$f[0]} = [$f[1], $f[2], $id];
        }
        close($ps) or return undef;
        return ($bad || !%row) ? undef : \%row;
    }
    # A start identity as #339 reads it: lstart, letters and digits only; empty when the pid is gone.
    sub identity {
        local $ENV{LC_ALL} = "C";
        open(my $ps, "-|", "ps", "-o", "lstart=", "-p", $_[0]) or return "";
        my $id = join("", <$ps>);
        close($ps);
        $id =~ s/[^A-Za-z0-9]//g;
        return $id;
    }
    # A registry entry, parsed (plan-p0-r2.md section 1). Returns a hash; {bad} names why it is malformed,
    # {claim} is undef when even the header cannot be read.
    sub parse_entry {
        my ($path) = @_;
        my %e = (members => {});
        open(my $fh, "<", $path) or return { bad => "unreadable", header => 0 };
        my $n = read($fh, my $text, 65537);
        close($fh);
        return { bad => "unreadable", header => 0 } unless defined $n;
        $e{text} = $text;
        return { %e, bad => "larger than 64 KiB", header => 0 } if length($text) > 65536;
        my @lines = split /\n/, $text, -1;
        my $tail = pop @lines;
        my $id = qr/[A-Za-z0-9]{1,64}/;
        my $pid = qr/[1-9][0-9]{0,9}/;
        if (@lines < 3 || $lines[0] ne "ae-gate-group 1" || $lines[1] !~ /^run ($pid) ($id)$/) {
            return { %e, bad => "no readable header", header => 0 };
        }
        @e{qw(spid sid)} = ($1, $2);
        return { %e, bad => "no readable claim line", header => 0 } unless $lines[2] =~ /^claim (.+)$/;
        $e{claim} = $1;
        $e{header} = 1;
        return { %e, bad => "the last line has no newline" } if $tail ne "";
        for my $i (3 .. $#lines) {
            if ($i == 3 && $lines[$i] =~ /^leader ($pid) ($id)$/) { @e{qw(g gid)} = ($1, $2); next }
            if ($i > 3 && defined $e{g} && $lines[$i] =~ /^member ($pid) ($id)$/) { $e{members}{$1} = $2; next }
            if ($i > 3 && $i == $#lines && defined $e{g} && $lines[$i] eq "lost") { $e{lost} = 1; next }
            return { %e, bad => "line " . ($i + 1) . " is not part of the grammar" };
        }
        $e{state} = defined $e{g} ? "running" : "pending";
        return \%e;
    }
    # The run set of an entry in one census: recorded pids alive with the same identity, the rows of
    # group G unless pid G now belongs to another process (G was reused), and every descendant of
    # those, to a fixed point. The supervisor itself is never part of it.
    sub run_set {
        my ($row, $e, $self) = @_;
        my %set;
        my %kept = (%{ $e->{members} }, $e->{g} => $e->{gid});
        for my $p (keys %kept) { $set{$p} = 1 if $row->{$p} && $row->{$p}[2] eq $kept{$p} }
        unless ($row->{ $e->{g} } && $row->{ $e->{g} }[2] ne $e->{gid}) {
            for my $p (keys %$row) { $set{$p} = 1 if $row->{$p}[1] == $e->{g} }
        }
        for (my $grew = 1; $grew;) {
            $grew = 0;
            for my $p (keys %$row) {
                next if $set{$p} || !$set{ $row->{$p}[0] };
                $set{$p} = 1;
                $grew = 1;
            }
        }
        delete $set{$self} if defined $self;
        return \%set;
    }

    if ($mode eq "check") {
        # lane-lock release: one census for every entry. Prints one suspect line per entry that keeps
        # the claim and exits 1 when there is any; removes the entries it proved empty.
        my ($dir, $owner) = @ARGV;
        if (-l $dir || !-d $dir) { print "suspect: groups: the registry $dir is not a plain directory\n"; exit 1 }
        opendir(my $dh, $dir) or do { print "suspect: groups: the registry $dir cannot be read\n"; exit 1 };
        my @names = sort grep { !/^\./ } readdir($dh);
        closedir($dh) or do { print "suspect: groups: the registry $dir cannot be read\n"; exit 1 };
        exit 0 unless @names;
        my $row = census();
        my $refused = 0;
        my $say = sub { print "suspect: $_[0]: $_[1]\n"; $refused = 1 };
        for my $name (@names) {
            my $path = "$dir/$name";
            my $e = parse_entry($path);
            my $mine = !$e->{header} || $e->{claim} eq $owner;
            if ($e->{bad}) { $say->($name, "malformed entry: $e->{bad}") if $mine; next }
            if ($e->{state} eq "pending") { $say->($name, "pending: its supervisor never confirmed a start") if $mine; next }
            if ($e->{lost}) { $say->($name, "lost: its supervisor could not record a member") if $mine; next }
            if (!$row) { $say->($name, "the process census failed") if $mine; next }
            my $set = run_set($row, $e, undef);
            $set->{ $e->{spid} } = 1 if $row->{ $e->{spid} } && $row->{ $e->{spid} }[2] eq $e->{sid};
            if (%$set) { $say->($name, "still running: " . join(" ", sort { $a <=> $b } keys %$set)) if $mine; next }
            # Proved empty, so no writer is left: remove it if it is still the text that was read.
            my $again = parse_entry($path);
            unlink($path) if defined $again->{text} && $again->{text} eq $e->{text};
        }
        exit($refused ? 1 : 0);
    }

    # Run mode: `run <command...>`. Cargo runs in a session of its own with no controlling terminal, so
    # no test can take the terminal of the lane (#149). This process stays in the process group of the caller as
    # the supervisor of the cargo group G: it records the run in the registry before cargo can exist, and
    # it does not end while any process of the run is left (#340).
    die "detached: usage: run <command...>\n" unless $mode eq "run" && @ARGV;
    my $groups = $ENV{AE_GATE_GROUPS} // "";
    my $clamp = sub { my ($v, $d) = @_; (defined $v && $v =~ /^[1-9][0-9]*$/ && $v <= $d) ? $v : $d };
    my $term_secs = $clamp->($ENV{AE_GATE_REAP_TERM_SECS}, 15);
    my $kill_secs = $clamp->($ENV{AE_GATE_REAP_KILL_SECS}, 5);
    my $self = $$;
    my $sid = identity($self);
    my ($entry, $tmp, $header);
    # Writes the entry by temp file and rename, so a reader sees a whole old or a whole new text.
    my $publish = sub {
        my ($text) = @_;
        open(my $fh, ">", $tmp) or return 0;
        my $ok = print {$fh} $text;
        return (close($fh) && $ok && rename($tmp, $entry)) ? 1 : 0;
    };
    # Step 1, before any fork: the pending entry with the claim this run serves (#343).
    # AE_LANE_CLAIM=<name> joins the claim of that name or does not start. Without it, the run
    # serves the holder unless a binding of the current owner line names another worktree:
    # then it serves no claim. Missing proof gives the run to the holder, never frees it. A
    # set AE_LANE_CLAIM, also an empty one, is a claim the caller means: it is never ignored.
    my $want = $ENV{AE_LANE_CLAIM};
    my $claim_name = qr/\A[A-Za-z0-9][A-Za-z0-9_.-]{0,63}\z/;
    my $refuse = sub { print STDERR "detached: refused: $_[0]\n"; exit 1 };
    if (defined $want && $want !~ $claim_name) {
        # The refusal stays one line: control characters are shown escaped, never raw.
        (my $shown = $want) =~ s/([\x00-\x1f\x7f])/sprintf("\\x%02x", ord($1))/ge;
        $refuse->("AE_LANE_CLAIM is not a lock name: \"$shown\"");
    }
    $refuse->("this run serves lane claim $want, but this checkout has no lane lock") if defined $want && $groups eq "";
    if ($groups ne "") {
        die "detached: no start identity for pid $self\n" if $sid eq "";
        # Only an owner file that is provably absent means an unlocked run. One that exists but
        # cannot be read, or holds no owner line, stops the run here, before any entry or child.
        my ($claim, $owner, $line) = ("free", $ENV{AE_GATE_OWNER} // "");
        if ($owner ne "" && open(my $fh, "<", $owner)) {
            $line = <$fh>;
            close($fh);
            chomp($line) if defined $line;
            die "detached: the lane lock owner $owner holds no owner line\n" unless defined $line && $line =~ /^[^\x00-\x1f]+$/;
        } elsif ($owner ne "" && !$!{ENOENT}) {
            die "detached: the lane lock owner $owner cannot be read: $!\n";
        }
        (my $holder = $line // "") =~ s/ .*//s;
        if (defined $want) {
            $refuse->("this run serves lane claim $want, but the lane is free") unless defined $line;
            $refuse->("this run serves lane claim $want, but the lane is held by $line") unless $holder eq $want;
            $claim = $line;
        } elsif (defined $line) {
            $claim = $line;
            my ($here, $bind) = ($ENV{AE_GATE_WORKTREE} // "", $ENV{AE_GATE_BINDING} // "");
            if ($here ne "" && $bind ne "" && !-l $bind && -f $bind && open(my $bh, "<", $bind)) {
                my $n = read($bh, my $text, 8193);
                close($bh);
                if (defined $n && $n <= 8192 && $text =~ m{\A([^\x00-\x1f]+)\n(/[^\x00-\x1f]*)\n\z} && $1 eq $line && $2 ne $here) {
                    my $claim_worktree = $2;
                    my $join = $holder =~ $claim_name ? "; to join it, run: export AE_LANE_CLAIM=$holder" : "";
                    print STDERR "detached: note: the lane is held by $line from $claim_worktree; this run in $here is not part of that claim$join\n";
                    $claim = "free";
                }
            }
        }
        make_path($groups, { error => \my $ignored });
        ($entry, $tmp) = ("$groups/$self.$sid", "$groups/.$self.$sid.tmp");
        $header = "ae-gate-group 1\nrun $self $sid\nclaim $claim\n";
        -d $groups && !-l $groups && $publish->($header) or die "detached: cannot register the run in $groups: $!\n";
    }
    # The claim proof is spent here: cargo and every test it runs start without it, so a scratch
    # recipe inside a test never inherits the claim of the gate that runs it.
    delete @ENV{qw(AE_LANE_CLAIM AE_GATE_BINDING AE_GATE_WORKTREE)};
    # Step 2: fork with the signals blocked. The child takes a session of its own, then waits for the
    # go byte: it never execs before the running entry is durable, and it exits on EOF.
    my ($set, $old) = (POSIX::SigSet->new(SIGINT, SIGTERM, SIGHUP), POSIX::SigSet->new);
    sigprocmask(SIG_BLOCK, $set, $old) or die "detached: sigprocmask: $!\n";
    pipe(my $go_r, my $go_w) or die "detached: pipe: $!\n";
    defined(my $g = fork) or die "detached: fork: $!\n";
    if (!$g) {
        close($go_w);
        setsid() or POSIX::_exit(127);
        $SIG{$_} = "DEFAULT" for qw(INT TERM HUP QUIT);
        POSIX::_exit(127) unless (sysread($go_r, my $byte, 1) // 0) == 1;
        close($go_r);
        sigprocmask(SIG_SETMASK, $old);
        exec { $ARGV[0] } @ARGV or do { print STDERR "detached: $ARGV[0]: $!\n"; POSIX::_exit(127) };
    }
    close($go_r);
    # Step 3: the running entry (leader G), then the go byte. A failure here reaps the blocked child
    # first, then removes the entry: cargo never starts.
    my $gid = identity($g);
    my (%kept, $marked);
    my $entry_text = sub { $header . "leader $g $gid\n" . join("", map { "member $_ $kept{$_}\n" } sort { $a <=> $b } keys %kept) . ($marked ? "lost\n" : "") };
    if ($groups ne "" && ($gid eq "" || !$publish->($entry_text->()))) {
        kill("KILL", $g);
        waitpid($g, 0);
        unlink($entry);
        die "detached: cannot record the run in $entry\n";
    }
    syswrite($go_w, "g", 1) == 1 or do { kill("KILL", $g); waitpid($g, 0); unlink($entry) if $entry; die "detached: cannot start $ARGV[0]\n" };
    close($go_w);
    # Step 4: a signal is passed to the cargo group at once and starts the cleanup; later ones only pass on.
    my ($first, $status, $reaped);
    for my $name (qw(INT TERM HUP)) {
        $SIG{$name} = sub { $first //= $name; kill($name, -$g) unless $reaped };
    }
    sigprocmask(SIG_SETMASK, $old);
    # Signals one pid, or group G, only while it is still the process the census saw.
    my $signal = sub {
        my ($name, $p, $id) = @_;
        kill($name, $p) if identity($p) eq $id;
    };
    # Step 5: watch, then reap. One census a second while cargo runs keeps every member it ever saw,
    # with its identity, also one that later leaves group G. Cleanup starts on the first signal or
    # when cargo ends with members left: TERM, the TERM grace, KILL, the KILL wait. A member set the
    # entry could not record starts the cleanup too, is retried every pass and ends the run as a suspect.
    my $e = { g => $g, gid => $gid, members => \%kept };
    my ($phase, $deadline, $last, $why, $dirty, $lost) = ("watch", 0, {});
    # The lost mark: a member the entry never recorded may have left group G, so a census of the stale
    # entry could prove nothing. The whole text with a last `lost` line, else that line appended in
    # place; release refuses a lost entry. True once one write landed.
    my $mark = sub {
        return 1 if $marked;
        $marked = 1;
        return 1 if $publish->($entry_text->());
        $marked = 0;
        if (open(my $fh, ">>", $entry)) {
            my $ok = print {$fh} "lost\n";
            $marked = (close($fh) && $ok) ? 1 : 0;
        }
        return $marked;
    };
    my $poll = sub {
        if (!$reaped && waitpid($g, WNOHANG) == $g) { ($status, $reaped) = ($?, 1) }
    };
    while (1) {
        $poll->();
        my $row = census();
        if ($row) {
            my $run = run_set($row, $e, $self);
            $last = { map { $_ => $row->{$_}[2] } keys %$run };
            my $changed = 0;
            for my $p (keys %kept) { if (!$run->{$p} && !($row->{$p} && $row->{$p}[2] eq $kept{$p})) { delete $kept{$p}; $changed = 1 } }
            for my $p (keys %$run) { next if $p == $g || exists $kept{$p}; $kept{$p} = $row->{$p}[2]; $changed = 1 }
            $dirty = 1 if $changed;
            if ($dirty && $groups ne "") { if ($publish->($entry_text->())) { $dirty = 0 } else { $lost = 1 } }
            last if $reaped && !%$run;
        }
        if ($phase eq "watch" && ($first || $reaped || $lost)) {
            ($phase, $deadline) = ("term", time + $term_secs);
            $signal->("TERM", $_, $last->{$_}) for keys %$last;
            kill("TERM", -$g) unless $row && $row->{$g} && $row->{$g}[2] ne $gid;
        } elsif ($phase eq "term" && time >= $deadline) {
            ($phase, $deadline) = ("kill", time + $kill_secs);
            $signal->("KILL", $_, $last->{$_}) for keys %$last;
            kill("KILL", -$g) unless $row && $row->{$g} && $row->{$g}[2] ne $gid;
        } elsif ($phase eq "kill" && time >= $deadline && $lost && !$mark->()) {
            # Neither the entry nor the mark holds the run, so only this live process keeps release
            # refused: it stays and reaps again (TERM, grace, KILL) until its own census proves empty.
            ($phase, $deadline) = ("term", time + $term_secs);
            $signal->("TERM", $_, $last->{$_}) for keys %$last;
            kill("TERM", -$g) unless $row && $row->{$g} && $row->{$g}[2] ne $gid;
        } elsif ($phase eq "kill" && time >= $deadline) {
            $why = $row ? "still running after KILL: " . join(" ", sort { $a <=> $b } keys %$last) : "the process census failed";
            last;
        }
        # Check only cargo between censuses. Its exit brings the next census forward.
        if ($phase eq "watch") {
            my $next = time + 1;
            for (1..50) { last if $first || $reaped || time >= $next; sleep(0.02); $poll->() }
        } else {
            sleep(0.1);
        }
    }
    # Step 6: the end. Proved empty: remove the entry (still ours) and end as cargo did. Otherwise the
    # entry stays for lane-lock release, which then keeps the lock with a suspect note.
    if (!$reaped && waitpid($g, defined $why ? WNOHANG : 0) == $g) { ($status, $reaped) = ($?, 1) }
    $status //= 0;
    $SIG{$_} = "DEFAULT" for qw(INT TERM HUP);
    # A lost run ends red and keeps its entry, marked when a write still lands. Unmarked, it got here
    # only with its census proved empty, so release may then remove the stale entry.
    if ($lost) {
        $why //= "a member could not be recorded";
        $why .= " (the lost mark could not be written)" unless $mark->();
    }
    if (defined $why) {
        print STDERR "detached: suspect: " . ($entry // "group $g") . ": $why\n";
        exit($first ? 128 + $signum{$first} : 1);
    }
    if ($groups ne "") {
        my $now = parse_entry($entry);
        unlink($entry) if defined $now->{spid} && $now->{spid} == $self && $now->{sid} eq $sid;
    }
    exit(128 + $signum{$first}) if $first;
    my $sig = $status & 127;
    exit($status >> 8) unless $sig;
    kill($sig, $$);
    exit(128 + $sig);
'''

# THE DETACHED STEP (#340, #342, #345), one copy for every recipe that starts cargo in a gate or a
# release: the test lane (`_tmux-isolated`), `rust-fmt-check`, `rust-lint`, `rust-fuzz-check`, the
# selector and the doctests of `test-affected`, `rust-deny`, and the cargo steps of `release` and
# `bundles`. `detached <command...>` runs one cargo step under the REAP supervisor, through `nest`:
# cargo gets a session of its own with no controlling terminal (#149), the run is recorded
# in the main checkout's registry under the claim it serves (#343) before cargo can exist, and the
# step ends only when no process of the run is left (#340). `nest` alone does not stop a cargo
# step: a TERM to the cargo pid leaves `cargo check` and its compilers running (#342, measured on
# the hp). A recipe includes `{{ NEST }}` before this text. The perl text is kept in `gate_reap`,
# so the supervisor gets the same argv as when `REAP` is written inline. Where `.local` or
# `.local/locks` cannot be a directory, `lane-lock claim` cannot make a lock either, so no claim
# exists to protect: the step runs without a registry, as outside a checkout. A registry that fails
# anywhere else stops cargo from starting.
DETACHED := '''
    gate_groups=""
    gate_owner=""
    gate_binding=""
    gate_worktree=""
    if gate_common="$(git rev-parse --git-common-dir 2>/dev/null)" && gate_common="$(cd -P "$gate_common" && pwd -P)" && [[ "${gate_common##*/}" == .git ]]; then
        gate_root="${gate_common%/.git}"
        if [[ ( -e "$gate_root/.local" && ! -d "$gate_root/.local" ) || ( -e "$gate_root/.local/locks" && ! -d "$gate_root/.local/locks" ) ]]; then
            echo "note: no gate process registry: $gate_root/.local/locks cannot be a directory, so no lane lock can be held for this checkout" >&2
        else
            gate_groups="$gate_root/.local/locks/groups"
            gate_owner="$gate_root/.local/locks/gate/owner"
            # Which claim the run serves (#343): the binding `lane-lock claim` wrote, and this
            # worktree's root computed exactly as the claim computes it (`pwd -P` of the toplevel).
            gate_binding="$gate_root/.local/locks/binding"
            if gate_top="$(git rev-parse --show-toplevel 2>/dev/null)" && gate_top="$(cd -P "$gate_top" && pwd -P)"; then
                gate_worktree="$gate_top"
            fi
        fi
    fi
    detached() {
        nest env AE_GATE_GROUPS="$gate_groups" AE_GATE_OWNER="$gate_owner" AE_GATE_BINDING="$gate_binding" \
            AE_GATE_WORKTREE="$gate_worktree" perl -e "$gate_reap" run "$@"
    }
''' + "gate_reap='" + REAP + "'\n"

# THE BASH FLOOR of a recipe that uses bash 4 syntax (#337). A recipe that opens with this refuses a
# bash older than 4.4 with a message and exit 1, before bash reads any later line. Without it, macOS
# /bin/bash 3.2 stops at the first construct it cannot parse (`[[ -v`, `exec {fd}<`, `local -A`,
# `mapfile`) and then returns the status of the recipe's `trap ... EXIT` command, so a gate that ran
# nothing exits 0; the trap sees `$?` as 0 there, so no trap can repair it. The 4.4 floor is the empty
# `"${a[@]}"` under `set -u` that older bash rejects. It is POSIX shell on purpose and sits BEFORE
# `set -euo pipefail`: a shell that does not know `pipefail` (dash) reaches it too, and it is one
# complete command, which a bash runs before it parses the rest of the script. tests/it/gate/bashfloor.rs
# pins the position, the version patterns, and that every recipe holding bash 4 syntax opens with it.
BASH_FLOOR := '''
    case "${BASH_VERSION-}" in
        4.[4-9].* | 4.[1-9][0-9].* | [5-9].* | [1-9][0-9].*) ;;
        *)
            echo "${0##*/}: refused: needs bash 4.4 or newer, found ${BASH_VERSION:-a shell that is not bash}; put a newer bash first on PATH (macOS: /opt/homebrew/bin) and run it again" >&2
            exit 1
            ;;
    esac
'''

# THE MERGE GATE (M1, one hop), what a slice passes before it lands, while a release still runs
# the whole suite on the hp (`just release-proof`, docs/development.md "The merge gate"). It runs
# the three checks of `just test` (fmt, lint, fuzz compile) and then only the tests the change
# reaches: every unit test, the guard modules `doors`, `floor` and `gate`, the integration
# modules the selector names, and the doctests when a `src/` file changed. The selector is
# `examples/affected.rs` (tests/it/gate/affected.rs): this recipe writes it the change as framed
# records, reads its answer strictly and prints why it chose the whole suite or how many
# integration tests the subset leaves out (the M1 gap). A change it cannot place runs the whole
# lane, and so does any failure of the producer or the selector. The checkout must be clean, and
# HEAD and its tree must not move from the start to the end, or the recipe refuses. It never
# writes the whole gate receipt: only a whole `just test` vouches for a tree. A green gate ends
# by writing the MERGE-GATE RECEIPT `<main checkout>/.local/gate-receipts/merge-<tree>`, which
# names HEAD, its tree, the merge-base it measured from, the verdict and the counts; `just
# release-proof` reads the hp's copy for proof (B) (docs/development.md "Release proof"). Like the
# whole receipt it is a report and never a failure. `base=<ref>` (default main)
# measures the change from the merge-base with that ref. `print=yes` measures the working tree
# instead, dirt included, and prints the selector's answer with every reason. It runs no test but
# may compile the selector, so run it inside a lane claim or at low load.

# Run the merge gate: the checks, then the tests the change reaches; print=yes only prints the selection
test-affected *args: _build-host
    #!/usr/bin/env bash
    {{ BASH_FLOOR }}
    set -euo pipefail
    {{ NEST }}
    {{ DETACHED }}
    {{ SIZING }}
    {{ RECEIPT }}
    {{ RECEIPT_INVENTORY }}
    base=main
    measured_base=""
    print=no
    for arg in "$@"; do
        case "$arg" in
            base=?*) base="${arg#base=}" ;;
            print=yes) print=yes ;;
            *) echo "usage: just test-affected [base=<ref>] [print=yes]" >&2; exit 2 ;;
        esac
    done
    refuse() { echo "test-affected: refused: $*" >&2; exit 1; }
    scratch="$(mktemp -d)"
    doc_dir=""
    trap 'status=$?; rm -rf "$scratch" ${doc_dir:+"$doc_dir"}; exit "$status"' EXIT
    mode=gate
    [[ "$print" == no ]] || mode=preview

    # HEAD, its tree and a clean checkout. Untracked files count: the tests would see them.
    identity() {
        local names dirt
        names="$(git rev-parse HEAD 'HEAD^{tree}' 2>/dev/null)" || { why="git cannot name HEAD and its tree"; return 1; }
        dirt="$(git --no-optional-locks status --porcelain --untracked-files=all 2>/dev/null)" || { why="git cannot read the status of the working tree"; return 1; }
        [[ -z "$dirt" ]] || { why="the working tree is not clean (untracked files count)"; return 1; }
        now="${names//$'\n'/ }"
    }
    steady() {
        identity || refuse "$why $1"
        [[ "$now" == "$start" ]] || refuse "HEAD or its tree moved $1 (${start:0:12} became ${now:0:12})"
    }

    # THE PRODUCER: the change as framed records, `<tag> <bytes>\n<payload>\n`, in the order
    # tests/it/gate/affected.rs `decode` reads them. It runs as an `if` condition, where `set -e`
    # stops nothing, so every git, cat and wc call is checked here. LC_ALL=C makes `${#x}` count bytes.
    record() { printf '%s %s\n%s\n' "$1" "${#2}" "$2" && records=$((records + 1)); }
    change() {
        if (($# == 3)); then
            printf 'change %s\n%s\0%s\0%s\n' "$((${#1} + ${#3} + ${#2} + 2))" "$1" "$3" "$2"
        else
            printf 'change %s\n%s\0%s\n' "$((${#1} + ${#2} + 1))" "$1" "$2"
        fi && records=$((records + 1))
    }
    # A file's bytes as a `new` or `old` record, read without a child process: a few hundred
    # files cost seconds when each needs its own `wc` and `cat`. `read -d ''` stops early only
    # at a NUL byte, so a file that holds one fails here instead of being cut short.
    content() {
        local fd text
        exec {fd}<"$3" || return 1
        if IFS= read -r -d '' text <&"$fd"; then
            exec {fd}<&-
            return 1
        fi
        exec {fd}<&-
        # A read error assigns nothing, not even the text read before it: `text` stays unset.
        [[ -v text ]] || return 1
        printf '%s %s\n%s\0%s\n' "$1" "$((${#2} + 1 + ${#text}))" "$2" "$text" && records=$((records + 1))
    }
    # A `.rs` file under `src/` or `tests/`, as the selector's `is_source` reads the name.
    source_path() { [[ ("$1" == src/* || "$1" == tests/*) && "$1" == *.rs && "${1##*/}" != .rs ]]; }
    produce() {
        local LC_ALL=C merge_base head status from path
        local -a sources=() modified=()
        local -A seen=()
        records=0
        merge_base="$(git merge-base HEAD "$base" 2>/dev/null)" || { why="git finds no merge-base of HEAD and $base"; return 1; }
        measured_base="$merge_base"
        head="$(git rev-parse HEAD 2>/dev/null)" || { why="git cannot name HEAD"; return 1; }
        if [[ "$mode" == gate ]]; then
            git diff -z --no-color --no-ext-diff --name-status -M "$merge_base" HEAD >"$scratch/diff" 2>/dev/null &&
                git ls-tree -r -z --name-only HEAD >"$scratch/tracked" 2>/dev/null &&
                : >"$scratch/untracked" || { why="git cannot list the change or the tree"; return 1; }
        else
            git diff -z --no-color --no-ext-diff --name-status -M "$merge_base" >"$scratch/diff" 2>/dev/null &&
                git ls-files -z --others --exclude-standard >"$scratch/untracked" 2>/dev/null &&
                git ls-files -z --cached --others --exclude-standard >"$scratch/tracked" 2>/dev/null || { why="git cannot list the change or the tree"; return 1; }
        fi
        record version 1 && record mode "$mode" && record base "$base" &&
            record merge-base "$merge_base" && record head "$head" || { why="the header could not be written"; return 1; }
        while IFS= read -r -d '' status; do
            case "$status" in
                R* | C*)
                    IFS= read -r -d '' from && IFS= read -r -d '' path || { why="git diff ended inside a rename"; return 1; }
                    change "$status" "$path" "$from" || return 1
                    ;;
                *)
                    IFS= read -r -d '' path || { why="git diff ended inside a record"; return 1; }
                    change "$status" "$path" || return 1
                    if [[ "$status" == [MT] ]] && source_path "$path"; then modified+=("$path"); fi
                    ;;
            esac
        done <"$scratch/diff"
        while IFS= read -r -d '' path; do change U "$path" || return 1; done <"$scratch/untracked"
        while IFS= read -r -d '' path; do
            [[ -z "${seen[$path]:-}" ]] || continue
            seen[$path]=1
            # A preview skips an indexed path the working tree no longer has.
            [[ "$mode" == gate || -e "$path" || -L "$path" ]] || continue
            record tracked "$path" || return 1
            if source_path "$path"; then sources+=("$path"); fi
        done <"$scratch/tracked"
        for path in "${sources[@]}"; do
            # Reader selection depends on the complete source inventory. Reject linked sources
            # and non-regular files before opening them.
            [[ -f "$path" && ! -L "$path" ]] || { why="$path is not a regular source file"; return 1; }
            content new "$path" "$path" || { why="$path cannot be read"; return 1; }
        done
        for path in "${modified[@]}"; do
            git cat-file blob "$merge_base:$path" >"$scratch/blob" 2>/dev/null &&
                content old "$path" "$scratch/blob" || { why="git cannot read $path at the merge-base"; return 1; }
        done
        record end "$records" || { why="the end record could not be written"; return 1; }
    }

    # THE CONSUMER: the selector's answer, line by line in its one order. Anything else is
    # malformed, and the gate then runs the whole lane.
    listed() {
        local want="$1" item
        shift
        for item in "$@"; do [[ "$item" != "$want" ]] || return 0; done
        return 1
    }
    parse_answer() {
        local -a lines terms
        local at=2 term reason_re='^reason [a-z][a-z0-9-]* .' counter_re='^counter (0|[1-9][0-9]{0,8}) (0|[1-9][0-9]{0,8})$'
        local module='[A-Za-z_][A-Za-z0-9_]*(::[A-Za-z_][A-Za-z0-9_]*)*'
        local filter_re="^kind\\(lib\\) \\| kind\\(bin\\) \\| \\(binary_id\\(ae::it\\) & test\\(/\\^\\(($module(\\|$module)*)\\)::/\\)\\)\$"
        verdict="" doctests="" check="" not_selected="" total="" filterset=""
        reasons=() owners=()
        [[ -s "$1" && -z "$(tail -c 1 "$1")" ]] || { why="the answer is empty or does not end with a newline"; return 1; }
        mapfile -t lines <"$1"
        [[ "${lines[0]-}" == "version 1" ]] || { why="line 1 is not 'version 1'"; return 1; }
        case "${lines[1]-}" in
            "verdict whole") verdict=whole ;;
            "verdict subset") verdict=subset ;;
            *) why="line 2 is not a verdict"; return 1 ;;
        esac
        while [[ "${lines[at]-}" =~ $reason_re ]]; do reasons+=("${lines[at]#reason }"); at=$((at + 1)); done
        while [[ "${lines[at]-}" == "owner "?* ]]; do owners+=("${lines[at]#owner }"); at=$((at + 1)); done
        while [[ "${lines[at]-}" == "why "?* ]]; do at=$((at + 1)); done
        case "${lines[at]-}" in
            "doctests yes" | "doctests no") doctests="${lines[at]#doctests }" ;;
            *) why="line $((at + 1)) is not 'doctests yes|no'"; return 1 ;;
        esac
        at=$((at + 1))
        case "${lines[at]-}" in
            "check yes" | "check no") check="${lines[at]#check }" ;;
            *) why="line $((at + 1)) is not 'check yes|no'"; return 1 ;;
        esac
        at=$((at + 1))
        if [[ "$verdict" == subset ]]; then
            [[ "${lines[at]-}" =~ $counter_re ]] && ((BASH_REMATCH[1] <= BASH_REMATCH[2])) || { why="line $((at + 1)) is not 'counter <N> <M>' with N <= M"; return 1; }
            not_selected="${BASH_REMATCH[1]}"
            total="${BASH_REMATCH[2]}"
            at=$((at + 1))
            [[ "${lines[at]-}" == "filterset "?* ]] || { why="line $((at + 1)) is not 'filterset <filterset>'"; return 1; }
            filterset="${lines[at]#filterset }"
            # Every unit test, then the selected owners: the three guards and only owner lines.
            [[ "$filterset" =~ $filter_re ]] || { why="the filterset is not 'kind(lib) | kind(bin) | (binary_id(ae::it) & test(/^(<owner>|…)::/))'"; return 1; }
            IFS='|' read -r -a terms <<<"${BASH_REMATCH[1]}"
            for term in {{ GUARD_MODULES }}; do
                listed "$term" "${terms[@]}" || { why="the filterset leaves out the guard $term"; return 1; }
            done
            for term in "${terms[@]}"; do
                listed "$term" "${owners[@]}" || { why="the filterset names $term, which no owner line selects"; return 1; }
            done
            at=$((at + 1))
            ((${#reasons[@]} == 0)) || { why="a subset names a reason"; return 1; }
        else
            ((${#reasons[@]} > 0 && ${#owners[@]} == 0)) || { why="a whole verdict names no reason, or names owners"; return 1; }
        fi
        [[ "${lines[at]-}" == end ]] || { why="line $((at + 1)) is not 'end'"; return 1; }
        ((at + 1 == ${#lines[@]})) || { why="lines follow 'end'"; return 1; }
    }
    selector() {
        selector_status=0
        detached nice -n 10 cargo run --locked --quiet --all-features --example affected <"$scratch/stream" >"$scratch/answer" || selector_status=$?
    }

    if [[ "$mode" == preview ]]; then
        size_counts
        produce >"$scratch/stream" || refuse "$why"
        selector
        ((selector_status == 0)) || refuse "the selector exited with status $selector_status"
        parse_answer "$scratch/answer" || refuse "the selector's answer is malformed: $why"
        cat "$scratch/answer"
        exit 0
    fi

    identity || refuse "$why"
    start="$now"
    # The lane's timings row (`TIMINGS`) names this caller and its verdict; the leaf recipes name
    # themselves and ignore the label.
    export AE_TIMINGS_RECIPE=test-affected
    nest just rust-fmt-check
    nest just rust-lint
    nest just rust-fuzz-check
    size_counts
    fallback=""
    if produce >"$scratch/stream"; then
        selector
        if ((selector_status != 0)); then
            fallback="selector-exit: the selector exited with status $selector_status"
        elif ! parse_answer "$scratch/answer"; then
            fallback="selector-output: $why"
        fi
    else
        fallback="producer: $why"
    fi
    steady "during the selection"
    if [[ -n "$fallback" ]]; then
        # Without an answer nothing is known about the change: the whole lane, and the install
        # checks too, because `install` may be part of it.
        verdict=whole check=yes
        reasons=()
        echo "test-affected: whole: $fallback" >&2
    fi
    if [[ "$verdict" == whole ]]; then
        for reason in "${reasons[@]}"; do
            echo "test-affected: whole: ${reason%% *}: ${reason#* }" >&2
        done
        export AE_TIMINGS_KIND=whole
        # `test-once` is the bare lane that never repeats a failed test: the merge gate has no repeats.
        nest just _tmux-isolated test-once
    else
        echo "test-affected: subset: ${owners[*]}" >&2
        echo "test-affected: not selected: $not_selected of $total integration tests (M1 gap)" >&2
        echo "test-affected: $filterset" >&2
        export AE_TIMINGS_KIND=subset
        nest just _tmux-isolated test -E "$filterset"
        if [[ "$doctests" == yes ]]; then
            # The doctests a filtered lane skips, sized and isolated as the release runs them.
            doc_dir="$(mktemp -d)"
            size_say "test-affected doctests"
            detached env -u TMUX -u TMUX_PANE TMPDIR="$doc_dir" TMUX_TMPDIR="$doc_dir" nice -n 10 cargo test --doc --locked --all-features -- --test-threads "$NEXTEST_TEST_THREADS"
        fi
    fi
    if [[ "$check" == yes ]]; then
        nest just check
    fi
    steady "while the tests ran"

    # THE MERGE-GATE RECEIPT, written under the conditions of the whole receipt: the run started
    # on a clean committed tree (refused above otherwise), every step ended green (set -e), and
    # HEAD and the tree are the same and still clean at the end (`steady` above) and once more
    # right before the publish. A run whose producer never named a merge-base writes none. The
    # file is built in the same directory, read back by the strict reader, then moved into place.
    # Whatever goes wrong is one `gate-receipt: not written:` line, and the gate stays green.
    merge_receipt_write() {
        local common root dir file tmp head tree base_tree key out
        read -r head tree <<<"$start"
        if [[ -z "$measured_base" ]]; then receipt_why="the selection named no merge-base"; return 1; fi
        base_tree="$(git rev-parse --verify -q "$measured_base^{tree}" 2>/dev/null)" || { receipt_why="git cannot name the tree of the merge-base $measured_base"; return 1; }
        common="$(git rev-parse --git-common-dir 2>/dev/null)" && root="$(receipt_root "$common")" || { receipt_why="not inside a git checkout"; return 1; }
        dir="$root/.local/gate-receipts"
        file="$dir/merge-$tree"
        if [[ -L "$root/.local" || -L "$dir" || -L "$file" ]] || [[ -e "$file" && ! -f "$file" ]]; then
            receipt_why="$file or a directory above it is not a plain file or directory"
            return 1
        fi
        if ! mkdir -p "$dir" 2>/dev/null || ! tmp="$(mktemp "$dir/.tmp.merge.XXXXXX" 2>/dev/null)"; then
            receipt_why="$dir is not a writable directory"
            return 1
        fi
        out="kind=merge-gate"$'\n'"version=1"$'\n'"tree=$tree"$'\n'"head=$head"$'\n'
        out+="base=$measured_base"$'\n'"base_tree=$base_tree"$'\n'"verdict=$verdict"$'\n'
        if [[ "$verdict" == whole ]]; then
            out+="selected=all"$'\n'"not_selected=0"$'\n'
        else
            out+="selected=$((total - not_selected))"$'\n'"not_selected=$not_selected"$'\n'
        fi
        for key in lock_hash toolchain_pin rustc nextest host time; do
            receipt_fact "$key" || { rm -f "$tmp"; return 1; }
            out+="$key=$fact"$'\n'
        done
        if ! printf '%s' "$out" >"$tmp" || ! merge_receipt_parse "$tmp"; then
            rm -f "$tmp"
            receipt_why="the receipt did not read back: ${receipt_why:-it could not be written}"
            return 1
        fi
        if ! identity || [[ "$now" != "$start" ]]; then
            rm -f "$tmp"
            receipt_why="${why:-HEAD or its tree moved} before the publish"
            return 1
        fi
        mv "$tmp" "$file" || { rm -f "$tmp"; receipt_why="$file could not be published"; return 1; }
        receipt_note "wrote $file"
    }
    merge_receipt_write || receipt_note "not written: $receipt_why"
    echo "test-affected: green ($verdict)" >&2

# ── Lane lock ────────────────────────────────────────────────────────

# One machine runs one gate at a time, so a slice takes the LANE LOCK before it
# runs `just test` and gives it back after. This recipe is that protocol, byte
# for byte what the hand-typed version did, so a holder on one spelling blocks
# a claimant on the other: the lock is the directory `<main checkout>/.local/locks/gate`
# recording its holder as one `owner` line, `<name> <UTC timestamp>`, which the recipe
# creates EXCLUSIVELY (noclobber, O_EXCL): that create is the claim, because `mkdir` is not
# atomic everywhere (uutils 0.10.0, Ubuntu 26.04, reports success for a directory that exists,
# so two claimants both "win" it). The hand protocol has no owner proof on such a host, the
# recipe has. `<main checkout>/.local/locks/next` names the one slice that may claim
# next (empty = the queue decides). The main checkout is resolved from
# `git rev-parse --git-common-dir`, so a linked worktree meets the same lock.
# `.local` is untracked: claim creates what it needs.
#
# THE QUEUE. A claim that may wait (wait-secs > 0) takes a TICKET in
# `<main checkout>/.local/locks/queue/`: an empty plain file named
# `<key>+<name>+<pid>+<identity>+<host>` (pid and `ps -o lstart=` identity of the recipe shell, as
# CANCEL-WAIT records them). Only names and file types are read, never content. It publishes the
# ticket through a DOOR `0+<name>+<pid>+<identity>+<host>` (Lamport's bakery): door, then key =
# max(largest key + 1, epoch seconds), then ticket, then the door goes. The order is the key, then the
# whole name in C order. A ticket is the HEAD when two looks in a row, each a full scan, find no other
# door standing (a door that vanishes mid-scan counts as standing) and no live, unsure or damaged entry
# ordered before it. The key is read after a claim scan, which removes stale entries first. Keys stop
# at 18 digits: while a live, unsure or damaged entry holds the largest key, a claim cannot take a
# ticket and waits, trying again on each poll. With `next` empty, or holding a reservation, only the
# head takes the free gate. `next` is read whole, once, as a plain file of at most 256 bytes; a link,
# anything longer or unreadable, or text that is not one claim name (trailing newlines aside) names no
# claim and blocks every claim. A `next` naming a claim, written by anyone else (the lead, a hand
# waiter, an old script or recipe), is MANUAL: it blocks every other name as before and lets the name
# it holds through whatever the queue order. While the head waits it RESERVES an empty `next` (or one
# another ticket reserved): it writes `nextby/<ticket>+new` holding its name, stamps it and a proof
# `nextby/<ticket>+<inode>` with one `touch -t` second; then one perl process checks the file against
# its proof, reads `next` again and renames the file to `next`. The
# reservation counts while `next` is that inode, unchanged (content, size, mtime): any later write
# makes it MANUAL. Every successful claim empties (truncates, never removes) a `next` naming it; any
# other end of a claim empties only its own reservation, and removes its door, ticket and the
# `nextby` files it created itself. A proof goes only once `next` is emptied or proven to be
# something else: on any doubt (an unwritable `next`, a change mid-check, a check that never reported) it stays, so a later pass
# can still prove the reservation. An entry whose claim is provably gone (this host, pid gone or
# reused) is removed by the next claim that sees it, with one line from the claim that removed it; a
# stale proof first empties `next` while `next` is still its reservation, through one open
# descriptor (perl: fstat, content, inode, mtime, the path still names it, then truncate). On any
# doubt (identity unreadable, another host) an entry counts as live. A DAMAGED entry (a name off the
# grammar, a link, not a plain file, not empty; in `nextby`, a proof that is not empty or a prepared
# file that does not hold exactly its name) is never removed by a claim: in the queue it is live at
# its key's place (no key = first) and named on every poll; `status` names both kinds; only a human
# removes one. Every unlink rechecks the entry's shape first. CANCEL-WAIT removes only the intact
# entries of the cancelled incarnation on this host, then its prepared file and, through its proof,
# its reservation. A claim of 0 writes no ticket and reads only `next`.
# Named residual: a writer outside the protocol whose write to `next` lands after the final recheck
# of `next` (the same file, size and mtime, or still absent) and before the rename or truncate that
# follows it is overwritten; a legacy waiter that relied on it can be stranded.
#
# WHICH RUNS A CLAIM OWNS (#343). After its owner create wins, a claim writes
# `<main checkout>/.local/locks/binding`: its exact owner line, then the canonical root
# (`pwd -P` of the toplevel) of the worktree it ran in. A run started without
# AE_LANE_CLAIM belongs to the claim only from that worktree; from another worktree it
# registers under no claim and never blocks the release. A run in another worktree
# that the claim did start names it: `AE_LANE_CLAIM=<name> just <recipe>`. A binding
# is proof only while its first line equals the current owner line; without one,
# every run counts as the holder's. Release removes the binding of its own claim.
#
# claim <name> [wait-secs]  take it, or with a wait queue (THE QUEUE) and poll every 30 s up to
#                           that many seconds, printing the holder; 0 = try once, no ticket. Exit 1
#                           when not taken. A taken claim prints `bind runs to this claim: export
#                           AE_LANE_CLAIM=<name>`.
# release <name>            give it back. Refused, lock untouched, when the owner line
#                           is not <name> (or not readable, or the directory holds anything
#                           but `owner`). It never removes a lock it cannot prove is yours.
#                           It works inside the directory it checked, so a release that stalls
#                           cannot remove the lock of whoever claims after it.
# cancel-wait <name>        stop a claim of that name that is still WAITING and that this
#                           machine's `claim` recorded when it began to wait. Never a holder, never
#                           a pid set, never a signal: see CANCEL-WAIT below. Exit 0 cancelled, 1 refused.
# status                    who holds it and how long, `next`, then the queue in order (name, age,
#                           live, unsure or stale, damaged entries); exit 0 free, 1 held.
#
# A `claim` and the `release` RECIPE (`just release`, not the `release` verb here, which never checks
# the disk, so a full disk cannot stop a holder giving its lock back) refuse, before any effect, when
# the checkout's, the shared lock directory's or cargo's volume is short of AE_LANE_MIN_FREE_GIB
# (default 20): a claim refused so takes no lock (DISKFREE).
#
# THERMAL (the hp is a laptop that throttled for hours under back-to-back gates). `claim` and `release`
# each print one line after their result line, `lane-lock: thermal at claim|release: package <T> C,
# package_throttle_count <N>`, read-only from sysfs: the package is `temp1_input` (millidegrees) of
# the hwmon whose `name` is `coretemp`, the count is cpu0's `thermal_throttle/package_throttle_count`.
# What cannot be read (macOS, no coretemp, no file, a non-number) prints `unknown` and never changes an
# exit status. The owner and binding lines stay as they are. Before a claim takes a FREE gate that the
# queue lets it take, it COOLS: while the package reads above AE_LANE_MAX_TEMP_C (default 75, whole
# degrees, 0 = off) it waits in AE_LANE_COOL_STEP_SECS steps (default 30) for at most
# AE_LANE_COOL_CAP_SECS (default 600), then says `claiming anyway` in one line and goes on. An unknown
# reading never waits. It happens once per claim, holds no gate, counts against the `wait-secs` budget
# (a claim of 0 still cools once, then tries once), and registers and sleeps like a waiting claim, so
# `cancel-wait` still stops it; a claim behind a holder or a queue name does not cool, it cools when
# the gate is free, so the reading is the box after the holder, not while the holder heats it. The
# step, the cap and AE_LANE_SYSFS_ROOT (the root of `/sys`, default `/`) are test seams; a bad value of
# any of them refuses with exit 2 before any effect.
#
# CANCEL-WAIT (ae-feedback 65). A waiting claim registers an incarnation directory
# `<main checkout>/.local/locks/waiting/w.XXXXXX` (mktemp: a path no later claim can recreate)
# holding exactly one state file, `waiting`, `acquiring` or `cancelled`, of one line
# `<name> <pid> <identity> <host>` (pid of the recipe shell, its `ps -o lstart=` letters and digits,
# `hostname`). The claim leaves WAITING with `mv waiting acquiring` before every attempt after the
# first; `cancel-wait` leaves it with `mv waiting cancelled`. One rename path, so exactly one
# of them wins: after a cancel wins, that claim can never reach `acquiring`, and a claim that has
# reached it can no longer be cancelled. Either rename refuses, moving nothing, when its source is
# not a plain file or its destination exists in any form. The claim sleeps in whole seconds and looks
# for `cancelled` after each, so a cancel ends it within about a second while the attempt, and the
# printed `waiting` line, keep the 30 s poll. A claim that cannot publish its record, or publish it
# again after an attempt, stops with a refusal rather than wait where nothing can cancel it.
# `cancel-wait` validates the one record naming <name> BEFORE it moves anything: the incarnation
# holds exactly one plain state file of exactly one well formed line, this host recorded it, its
# pid is alive with the recorded identity, the gate holder is another name, the state is `waiting`.
# Any doubt refuses and leaves it alone. A record whose process is provably gone, in any state, is
# stale: `cancel-wait` removes it and never counts it. Concurrent claims of the same name may
# coexist (the owner line still decides acquisition); `cancel-wait` refuses when more than one live
# record names it. A SIGKILLed claim leaves such a stale directory.
#
# NEVER AUTO-STEAL, NEVER AUTO-BREAK. A lock whose holder is gone is REPORTED
# ("suspect") and left standing: a human or the lead clears it, by hand, after
# asking the holder. A stale-lock cleanup once removed an ACTIVE gate. Age alone
# cannot prove a holder dead, so nothing here acts on it. The queue check and the
# claim are two steps, as they were by hand: the queue and `next` order, the owner create is the lock.

# Claim, release or inspect the gate lane lock: claim NAME [WAIT-SECS] | release NAME | cancel-wait NAME | status
[no-exit-message]
lane-lock verb name="" wait="0":
    @exec bash -c {{ quote(LANE_LOCK) }} lane-lock "$@" {{ quote(REAP) }}

# A shebang recipe needs a Just temp file before bash starts. Release must also work after the
# caller's TMPDIR has been removed, so pass the existing bash body directly.
LANE_LOCK := DISKFREE + "\n" + '''
    set -euo pipefail
    verb="$1"
    name="${2:-}"
    wait="${3:-0}"
    poll=30
    suspect_secs=3600
    usage() { echo "usage: just lane-lock claim <name> [wait-secs] | release <name> | cancel-wait <name> | status" >&2; exit 2; }
    refuse() { echo "lane-lock: refused: $*" >&2; exit 1; }
    validate_args() {
        case "$verb" in
            claim | release | cancel-wait) [[ -n "$name" ]] || usage ;;
            status) ;;
            *) usage ;;
        esac
        if [[ -n "$name" && ! "$name" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$ ]]; then
            echo "lane-lock: refused: a lock name is [A-Za-z0-9][A-Za-z0-9_.-]{0,63}, got '$name'" >&2
            exit 2
        fi
        # Whole seconds without a leading zero: bash would read 08 as an invalid octal number.
        [[ "$wait" =~ ^(0|[1-9][0-9]{0,5})$ ]] || { echo "lane-lock: refused: wait is whole seconds without a leading zero, got '$wait'" >&2; exit 2; }
    }
    # Release installs its failure report before validating the request.
    [[ "$verb" == release ]] || validate_args
    common="$(git rev-parse --git-common-dir 2>/dev/null)" || refuse "not inside a git checkout"
    common="$(cd -P "$common" && pwd -P)"
    [[ "${common##*/}" == .git ]] || refuse "the git common dir $common is not <checkout>/.git"
    root="${common%/.git}"
    locks="$root/.local/locks"
    gate="$locks/gate"
    owner_file="$gate/owner"
    next_file="$locks/next"
    # Seconds since the UTC timestamp $1, or nothing when it does not parse. BSD date first, then GNU.
    age_of() {
        local since
        since="$(date -u -j -f '%Y-%m-%dT%H:%M:%SZ' "$1" +%s 2>/dev/null || date -u -d "$1" +%s 2>/dev/null || true)"
        [[ "$since" =~ ^[0-9]+$ ]] || return 0
        echo $(( $(date +%s) - since ))
    }
    # The inode of directory $1. `ls -di` is the one spelling BSD and GNU share (`stat` differs).
    # shellcheck disable=SC2012
    inode_of() { ls -di "$1" | awk '{print $1}'; }
    # The claim: the owner line created EXCLUSIVELY. Noclobber makes bash open it with O_EXCL; the
    # subshell keeps it from reaching anything else in the recipe. Fails when the line exists.
    claim_owner() {
        claim_line="$name $(date -u +%FT%TZ)"
        ( set -C; printf '%s\n' "$claim_line" >"$owner_file" ) 2>/dev/null
    }
    binding_file="$locks/binding"
    # The binding of the claim just won (#343): its owner line and the canonical root of this
    # worktree, by temp file and rename. Run only by the holder, so no other claim can race it.
    # A binding that cannot be written must not outlive this claim with an older owner line:
    # without one, every run counts as this claim's, never as free.
    bind_claim() {
        local top tmp="$locks/.binding.$$"
        if top="$(git rev-parse --show-toplevel 2>/dev/null)" && top="$(cd -P "$top" && pwd -P)" &&
            [[ "$top" == /* && "$top" != *$'\n'* && ! -d "$binding_file" ]] &&
            printf '%s\n%s\n' "$claim_line" "$top" >"$tmp" 2>/dev/null && mv "$tmp" "$binding_file" 2>/dev/null; then
            return 0
        fi
        rm "$tmp" 2>/dev/null || true
        [[ ! -f "$binding_file" || -L "$binding_file" ]] || rm "$binding_file" 2>/dev/null || true
        echo "note: $binding_file could not be written: every run while $name holds the lane counts as its own"
    }
    span() {
        local s=$1
        (( s >= 0 )) || s=0
        if (( s >= 3600 )); then printf '%dh%02dm' $((s / 3600)) $((s % 3600 / 60))
        elif (( s >= 60 )); then printf '%dm%02ds' $((s / 60)) $((s % 60))
        else printf '%ds' "$s"; fi
    }
    # Fills h_line (the owner line, "" when unrecorded), h_name, h_age (seconds, "" when unknown).
    read_holder() {
        local ts
        h_line=""
        h_name=""
        h_age=""
        if [[ -f "$owner_file" && ! -L "$owner_file" ]]; then
            h_line="$(head -n 1 "$owner_file" 2>/dev/null || true)"
        fi
        h_name="${h_line%% *}"
        if [[ "$h_line" == *" "* ]]; then
            ts="${h_line#* }"
            h_age="$(age_of "${ts%% *}")"
        fi
    }
    # One line naming the holder. Needs read_holder first.
    holder_words() {
        if [[ -z "$h_name" ]]; then
            echo "held, but no owner recorded (a claim is mid-write, or one died before writing it)"
        elif [[ -n "$h_age" ]]; then
            echo "held by $h_line (age $(span "$h_age"))"
        else
            echo "held by $h_line (age unknown)"
        fi
    }
    # Observe the current path after a failed release. The entered directory can now be
    # detached from the path, or another holder might have claimed the lane in the meantime.
    report_release_failure() {
        local status=$?
        ((status != 0)) || return 0
        if [[ -d "$gate" && ! -L "$gate" ]]; then
            owner_file="$gate/owner"
            read_holder
            if [[ -z "$h_name" && -n "${removed_owner:-}" &&
                "$(inode_of "$gate" 2>/dev/null)" == "$entered" ]]; then
                echo "lane-lock: lock still held; no owner recorded, last held by $removed_owner" >&2
            else
                echo "lane-lock: lock still $(holder_words)" >&2
            fi
        elif [[ -e "$gate" || -L "$gate" ]]; then
            echo "lane-lock: lock path $gate still exists; no owner can be read" >&2
        fi
    }
    waiting="$locks/waiting"
    # A process's start identity: its `ps -o lstart=` start time, keeping the ASCII letters and digits
    # (the same reading `_tmux-isolated` and tests/it/parity.rs make).
    proc_identity() { env LC_ALL=C ps -o lstart= -p "$1" 2>/dev/null | env LC_ALL=C tr -cd 'A-Za-z0-9'; }
    # claimant_state PID IDENTITY: alive when the pid is the recorded process, gone when no such
    # process exists or the pid now has another identity, unsure when it exists but cannot be read.
    claimant_state() {
        local pid="$1" ident="$2" error current
        if error="$(env LC_ALL=C kill -0 "$pid" 2>&1)" || [[ "$error" != *"No such process"* ]]; then
            current="$(proc_identity "$pid" || true)"
            if [[ -z "$current" ]]; then echo unsure; elif [[ "$current" == "$ident" ]]; then echo alive; else echo gone; fi
        else
            echo gone
        fi
    }
    # The incarnation of a claim that is waiting (see CANCEL-WAIT above): its directory, empty until
    # the claim first waits, and the state this claim last published in it, `waiting` or `acquiring`.
    inc=""
    inc_state=""
    inc_remove() {
        [[ -n "${1:-}" ]] || return 0
        rm -f "$1/waiting" "$1/acquiring" "$1/cancelled" "$1/.new" 2>/dev/null || true
        rmdir "$1" 2>/dev/null || true
    }
    # state_move DIR FROM TO: the one rename of the protocol, on a state file of DIR. It moves nothing
    # unless FROM is a plain file and TO does not exist in any form (a directory named TO would
    # otherwise take the file in), so a conflicting state refuses, never half-moves.
    state_move() {
        [[ -f "$1/$2" && ! -L "$1/$2" && ! -e "$1/$3" && ! -L "$1/$3" ]] || return 1
        mv "$1/$2" "$1/$3" 2>/dev/null
    }
    # Enter or re-enter WAITING. The first time the claim creates its incarnation (state file written
    # whole, then renamed into place); after an attempt that did not win, `acquiring` goes back to
    # `waiting`. A claim that cannot publish that state does not wait: it stops, since nothing could
    # cancel it while it sleeps and then takes the lock.
    wait_register() {
        local ident host
        if [[ -n "$inc" ]]; then
            state_move "$inc" acquiring waiting || refuse "this claim could not publish its waiting record again under $inc; it stops rather than wait where nothing can cancel it"
            inc_state=waiting
            return 0
        fi
        ident="$(proc_identity $$ || true)"
        host="$(hostname 2>/dev/null || true)"
        if [[ -n "$ident" && "$host" =~ ^[A-Za-z0-9._-]+$ ]] &&
            mkdir -p "$waiting" 2>/dev/null &&
            [[ -d "$waiting" && ! -L "$waiting" ]] &&
            inc="$(mktemp -d "$waiting/w.XXXXXX" 2>/dev/null)" &&
            printf '%s %s %s %s\n' "$name" "$$" "$ident" "$host" >"$inc/.new" 2>/dev/null &&
            mv "$inc/.new" "$inc/waiting" 2>/dev/null; then
            inc_state=waiting
            return 0
        fi
        inc_remove "$inc"
        inc=""
        refuse "this claim could not register under $waiting (its process identity or the host name cannot be read, or the directory cannot be written); it stops rather than wait where nothing can cancel it"
    }
    # WAITING to ACQUIRING before an attempt. A failed rename means the record was taken (a cancel won)
    # or is gone or conflicts: either way no attempt is made.
    wait_leave() {
        [[ -n "$inc" && "$inc_state" == waiting ]] || return 0
        if ! state_move "$inc" waiting acquiring; then
            if [[ -f "$inc/cancelled" && ! -L "$inc/cancelled" ]]; then
                echo "lane-lock: cancelled: the waiting claim of $name was cancelled; nothing was claimed" >&2
                exit 1
            fi
            refuse "the waiting record of this claim is gone or conflicts under $inc; nothing was claimed"
        fi
        inc_state=acquiring
    }
    # Sleep whole seconds, looking for a cancel after each.
    nap() {
        local left="$1"
        while ((left > 0)); do
            sleep 1
            left=$((left - 1))
            if [[ -n "$inc" && -f "$inc/cancelled" && ! -L "$inc/cancelled" ]]; then
                echo "lane-lock: cancelled: the waiting claim of $name was cancelled; nothing was claimed" >&2
                exit 1
            fi
        done
    }
    # read_record DIR: DIR must be a plain directory holding exactly one entry, a plain file named
    # `waiting`, `acquiring` or `cancelled`, whose whole content is exactly one line
    # `<name> <pid> <identity> <host>`. Returns 0 with r_state, r_name, r_pid, r_ident and r_host set;
    # otherwise 1 with the reason in r_why. Nothing is moved or removed.
    read_record() {
        local dir="$1" entry count=0 line
        local re='^([A-Za-z0-9][A-Za-z0-9_.-]{0,63}) ([0-9]+) ([A-Za-z0-9]+) ([A-Za-z0-9._-]+)$'
        r_why=""
        r_state=""
        r_name=""
        r_pid=""
        r_ident=""
        r_host=""
        [[ -d "$dir" && ! -L "$dir" ]] || { r_why="it is not a plain directory"; return 1; }
        for entry in "$dir"/* "$dir"/.[!.]* "$dir"/..?*; do
            [[ -e "$entry" || -L "$entry" ]] || continue
            count=$((count + 1))
            r_state="${entry##*/}"
        done
        ((count == 1)) || { r_why="it holds $count entries, not exactly one state file"; return 1; }
        case "$r_state" in
            waiting | acquiring | cancelled) ;;
            *) r_why="its one entry is not a state file"; return 1 ;;
        esac
        [[ -f "$dir/$r_state" && ! -L "$dir/$r_state" ]] || { r_why="its state is not a plain file"; return 1; }
        line="$(cat "$dir/$r_state" 2>/dev/null)" || { r_why="its state cannot be read"; return 1; }
        if [[ "$line" == *$'\n'* ]] || ! printf '%s\n' "$line" | cmp -s - "$dir/$r_state"; then
            r_why="its state is not exactly one line"
            return 1
        fi
        [[ "$line" =~ $re ]] || { r_why="its line is not well formed"; return 1; }
        r_name="${BASH_REMATCH[1]}"
        r_pid="${BASH_REMATCH[2]}"
        r_ident="${BASH_REMATCH[3]}"
        r_host="${BASH_REMATCH[4]}"
    }
    # THERMAL (see the header). thermal_read fills t_milli (the package in millidegrees, "" when it
    # cannot be read) and t_count (the cpu0 package throttle count, `unknown` when it cannot be read).
    # Every read is guarded: no reading can fail a claim, a release or the cool-down.
    # AE_LANE_SYSFS_ROOT is the root of `/sys` and a test seam. A hwmon entry is a symlink.
    thermal_root="${AE_LANE_SYSFS_ROOT:-/}"
    thermal_root="${thermal_root%/}"
    thermal_read() {
        local dir raw
        t_milli=""
        t_count=unknown
        # A relative root would resolve against the directory `release` has just removed: read nothing.
        [[ -z "$thermal_root" || "$thermal_root" == /* ]] || return 0
        for dir in "$thermal_root"/sys/class/hwmon/hwmon*; do
            [[ -r "$dir/name" && -r "$dir/temp1_input" ]] || continue
            [[ "$(cat "$dir/name" 2>/dev/null || true)" == coretemp ]] || continue
            raw="$(cat "$dir/temp1_input" 2>/dev/null || true)"
            if [[ "$raw" =~ ^[0-9]{1,7}$ ]]; then
                t_milli=$((10#$raw))
                break
            fi
        done
        raw="$(cat "$thermal_root/sys/devices/system/cpu/cpu0/thermal_throttle/package_throttle_count" 2>/dev/null || true)"
        if [[ "$raw" =~ ^[0-9]{1,18}$ ]]; then t_count="$raw"; fi
        return 0
    }
    # `package 61.2 C` from t_milli, or `package unknown`.
    thermal_temp() {
        if [[ -n "$t_milli" ]]; then
            echo "package $((t_milli / 1000)).$((t_milli % 1000 / 100)) C"
        else
            echo "package unknown"
        fi
    }
    # The log line of a claim or a release: `thermal_line claim|release`.
    thermal_line() {
        thermal_read
        echo "lane-lock: thermal at $1: $(thermal_temp), package_throttle_count $t_count"
    }
    # The settings of the cool-down, refused with exit 2 like the disk floor when malformed.
    thermal_settings() {
        max_temp="${AE_LANE_MAX_TEMP_C:-75}"
        cool_step="${AE_LANE_COOL_STEP_SECS:-30}"
        cool_cap="${AE_LANE_COOL_CAP_SECS:-600}"
        if [[ -n "$thermal_root" && "$thermal_root" != /* ]]; then
            echo "lane-lock: refused: AE_LANE_SYSFS_ROOT is an absolute path, got '$thermal_root'" >&2
            exit 2
        fi
        if [[ ! "$max_temp" =~ ^(0|[1-9][0-9]{0,2})$ ]]; then
            echo "lane-lock: refused: AE_LANE_MAX_TEMP_C is whole degrees Celsius without a leading zero (0 turns the wait off), got '$max_temp'" >&2
            exit 2
        fi
        if [[ ! "$cool_step" =~ ^[1-9][0-9]{0,3}$ ]]; then
            echo "lane-lock: refused: AE_LANE_COOL_STEP_SECS is whole seconds from 1 without a leading zero, got '$cool_step'" >&2
            exit 2
        fi
        if [[ ! "$cool_cap" =~ ^(0|[1-9][0-9]{0,4})$ ]]; then
            echo "lane-lock: refused: AE_LANE_COOL_CAP_SECS is whole seconds without a leading zero, got '$cool_cap'" >&2
            exit 2
        fi
    }
    # THE COOL-DOWN. Sets cooled=1 and cool_slept=1 when it slept at all. It runs at most once per
    # claim, only where the claim is about to take a free gate, and holds no gate. The first sleep
    # registers the claim as WAITING (wait_register) and every sleep is a `nap`, so `cancel-wait`
    # finds and stops it; the caller then `continue`s, and the loop's own wait_leave moves the claim
    # to ACQUIRING before the attempt. A reading that is gone or at most the threshold ends it quietly.
    cooled=0
    cool_slept=0
    cool_down() {
        local began now left limit
        cooled=1
        ((max_temp > 0)) || return 0
        limit=$((max_temp * 1000))
        began="$(date +%s)"
        while :; do
            thermal_read
            if [[ -z "$t_milli" ]] || ((t_milli <= limit)); then return 0; fi
            now="$(date +%s)"
            left=$((cool_cap - (now - began)))
            if ((left <= 0)); then
                echo "lane-lock: cooling stopped after $((now - began))s at $(thermal_temp), above $max_temp C (AE_LANE_MAX_TEMP_C); claiming anyway" >&2
                return 0
            fi
            if ((cool_slept == 0)); then
                if ((reserve_ok)); then reserve_next; fi
                wait_register
                cool_slept=1
            fi
            echo "lane-lock: cooling, ${left}s left: $(thermal_temp) is above $max_temp C (AE_LANE_MAX_TEMP_C)" >&2
            if ((left < cool_step)); then nap "$left"; else nap "$cool_step"; fi
        done
    }
    # THE QUEUE (see the header). Its entries are hostile input: a name is matched against an exact
    # grammar and a file's type is tested; content is opened only through q_perl, at most 256 bytes.
    queue="$locks/queue"
    nextby="$locks/nextby"
    key_re='^(0|[1-9][0-9]{0,17})\+'
    entry_re='^(0|[1-9][0-9]{0,17})\+([A-Za-z0-9][A-Za-z0-9_.-]{0,63})\+([1-9][0-9]{0,9})\+([A-Za-z0-9]{1,64})\+([A-Za-z0-9._-]{1,64})$'
    proof_re='^([1-9][0-9]{0,17}\+([A-Za-z0-9][A-Za-z0-9_.-]{0,63})\+([1-9][0-9]{0,9})\+([A-Za-z0-9]{1,64})\+([A-Za-z0-9._-]{1,64}))\+([1-9][0-9]{0,19}|new)$'
    # q_perl MODE PATH ...: every read of `next` and every removal in the queue, on one open
    # descriptor or one lstat, never through a link, at most 256 bytes of content.
    # `read NEXT NEXTBY` prints one line: a kind, a space and a text. The kind is `empty` (absent
    # or a plain empty file), `manual` (one claim name, trailing newlines aside), `auto` (that name,
    # the content exactly `NAME\n`, and NEXTBY, read entry by entry only then, holds an empty proof
    # of its inode and mtime) or `opaque` (anything else: a link, not a plain file, longer than 256
    # bytes, unreadable, changed while read, or no claim name), whose text says why.
    # `publish PREP PROOF NAME NEXT NEXTBY` renames PREP onto NEXT only when PREP is still exactly
    # what PROOF names (inode, `NAME\n`, mtime) and NEXT, read the same way, is empty or another
    # name's reservation, all in one process just before the rename. `reclaim NEXT PROOF NAME INODE` (that
    # reservation) and `clear NEXT NAME` (a `next` naming NAME) truncate it after a read-only check, a
    # writable open of the same file, an unchanged size and mtime, and the path still naming it.
    # `canon PATH empty|prep NAME` checks an entry's shape (empty, or exactly `NAME\n`); `unlink`
    # checks it and removes it. Exit codes: 0 done (truncated, renamed, removed, canonical), 1 doubt
    # (nothing changed; try again later), 2 verified otherwise (not that reservation, not naming NAME,
    # not publishable, damaged), 3 gone (the entry, the prepared file, or the proof of a reclaim).
    # Any other exit (a signal, a perl failure) leaves the outcome unknown: the caller keeps what it
    # tracks, and every proof stays.
    q_perl='
        use strict;
        use warnings;
        use Fcntl qw(O_RDONLY O_RDWR O_NONBLOCK O_NOFOLLOW :mode);
        use Time::HiRes qw(stat lstat);
        my ($mode, $path, @rest) = @ARGV;
        my $limit = 256;
        my $grammar = qr/\A[A-Za-z0-9][A-Za-z0-9_.-]{0,63}\z/;
        sub whole {
            my ($fh, $size) = @_;
            return undef if $size > $limit;
            my $text = "";
            my $got = sysread($fh, $text, $limit + 1);
            return undef unless defined $got && $got == $size;
            return $text;
        }
        my $proof_name = qr/\A[1-9][0-9]{0,17}\+([A-Za-z0-9][A-Za-z0-9_.-]{0,63})\+[1-9][0-9]{0,9}\+[A-Za-z0-9]{1,64}\+[A-Za-z0-9._-]{1,64}\+([1-9][0-9]{0,19})\z/;
        my @seen;
        sub observe {
            my ($next, $dir) = @_;
            my $fh;
            @seen = ();
            unless (sysopen($fh, $next, O_RDONLY | O_NONBLOCK | O_NOFOLLOW)) {
                return ("empty", "") if $!{ENOENT};
                return ("opaque", $!{ELOOP} ? "it is a symbolic link" : "it cannot be read");
            }
            my @f = stat($fh) or return ("opaque", "it cannot be read");
            @seen = @f;
            return ("opaque", "it is not a plain file") unless S_ISREG($f[2]);
            return ("empty", "") if $f[7] == 0;
            return ("opaque", "it is longer than $limit bytes") if $f[7] > $limit;
            my $text = whole($fh, $f[7]);
            return ("opaque", "it changed while it was read") unless defined $text;
            (my $line = $text) =~ s/\n+\z//;
            if ($line !~ $grammar) {
                (my $shown = $line) =~ s/([^\x21-\x7e])/sprintf("\\x%02x", ord($1))/ge;
                return ("opaque", "it holds \"$shown\", not one claim name");
            }
            return ("manual", $line) unless $text eq "$line\n";
            my @d = lstat($dir) or return ("manual", $line);
            return ("manual", $line) unless S_ISDIR($d[2]);
            opendir(my $dh, $dir) or return ("manual", $line);
            while (defined(my $base = readdir($dh))) {
                next unless $base =~ $proof_name && $1 eq $line && $2 eq "$f[1]";
                my @q = lstat("$dir/$base") or next;
                next unless S_ISREG($q[2]) && $q[7] == 0 && $q[9] == $f[9];
                return ("auto", $line);
            }
            return ("manual", $line);
        }
        if ($mode eq "read") {
            my ($kind, $text) = observe($path, $rest[0]);
            print "$kind $text\n";
            exit 0;
        }
        if ($mode eq "publish") {
            my ($proof, $name, $next, $dir) = @rest;
            my ($ino) = $proof =~ /\+([1-9][0-9]{0,19})\z/ or exit 1;
            my @l = lstat($path) or exit($!{ENOENT} ? 3 : 1);
            exit 2 unless S_ISREG($l[2]) && "$l[1]" eq $ino && $l[7] == length($name) + 1;
            sysopen(my $fh, $path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW) or exit 1;
            my @f = stat($fh) or exit 1;
            exit 2 unless $f[0] == $l[0] && $f[1] == $l[1];
            my $text = whole($fh, $f[7]);
            exit 2 unless defined $text && $text eq "$name\n";
            my @p = lstat($proof) or exit 1;
            exit 2 unless S_ISREG($p[2]) && $p[7] == 0 && $p[9] == $f[9];
            my ($kind, $held) = observe($next, $dir);
            exit 2 unless $kind eq "empty" || ($kind eq "auto" && $held ne $name);
            # The final checks, last before the rename: the prepared file, its proof, and `next`
            # still exactly as observed (absent, or the same dev, inode, size and mtime). Any change
            # since is kept and retried later; only a write after these checks is overwritten.
            my @g = lstat($path) or exit 1;
            exit 1 unless $g[0] == $f[0] && $g[1] == $f[1] && $g[7] == $f[7] && $g[9] == $f[9];
            my @q = lstat($proof) or exit 1;
            exit 1 unless S_ISREG($q[2]) && $q[7] == 0 && $q[9] == $f[9];
            my @n = lstat($next);
            if (@seen) {
                exit 1 unless @n && $n[0] == $seen[0] && $n[1] == $seen[1] && $n[7] == $seen[7] && $n[9] == $seen[9];
            } else {
                exit 1 if @n || !$!{ENOENT};
            }
            exit(rename($path, $next) ? 0 : 1);
        }
        if ($mode eq "canon" || $mode eq "unlink") {
            my ($kind, $name) = @rest;
            my @l = lstat($path) or exit($!{ENOENT} ? 3 : 1);
            exit 2 unless S_ISREG($l[2]);
            if ($kind eq "empty") {
                exit 2 unless $l[7] == 0;
            } else {
                exit 2 unless $l[7] == length($name) + 1;
                sysopen(my $fh, $path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW) or exit 1;
                my @f = stat($fh) or exit 1;
                exit 1 unless $f[0] == $l[0] && $f[1] == $l[1];
                my $text = whole($fh, $f[7]);
                exit 2 unless defined $text && $text eq "$name\n";
            }
            exit 0 if $mode eq "canon";
            exit(unlink($path) == 1 ? 0 : ($!{ENOENT} ? 3 : 1));
        }
        my $fh;
        sysopen($fh, $path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW) or exit(($!{ENOENT} || $!{ELOOP}) ? 2 : 1);
        my @f = stat($fh) or exit 1;
        exit 2 unless S_ISREG($f[2]) && $f[7] > 0 && $f[7] <= $limit;
        my $text = whole($fh, $f[7]);
        exit 1 unless defined $text;
        (my $line = $text) =~ s/\n+\z//;
        if ($mode eq "clear") {
            exit 2 unless $line eq $rest[0];
        } elsif ($mode eq "reclaim") {
            my ($proof, $name, $ino) = @rest;
            exit 2 unless $text eq "$name\n" && "$f[1]" eq $ino;
            my @p = lstat($proof) or exit($!{ENOENT} ? 3 : 1);
            exit 1 unless S_ISREG($p[2]) && $p[7] == 0;
            exit 2 unless $p[9] == $f[9];
        } else {
            exit 1;
        }
        sysopen(my $wh, $path, O_RDWR | O_NONBLOCK | O_NOFOLLOW) or exit 1;
        my @w = stat($wh) or exit 1;
        exit 1 unless $w[0] == $f[0] && $w[1] == $f[1] && $w[7] == $f[7] && $w[9] == $f[9];
        my @n = lstat($path) or exit 1;
        exit 1 unless $n[0] == $f[0] && $n[1] == $f[1] && $n[7] == $f[7] && $n[9] == $f[9];
        truncate($wh, 0) or exit 1;
        exit 0;
    '
    q_run() { perl -e "$q_perl" "$@" 2>/dev/null; }
    here=""
    host_here() { [[ -n "$here" ]] || here="$(hostname 2>/dev/null || true)"; }
    # A hostile name, quoted so that printing it runs and shows nothing but its bytes.
    shown() {
        local LC_ALL=C
        printf '%q' "$1"
    }
    # entry_state DIR BASE: one queue entry. Sets e_kind (door, ticket, damaged, or `vanished <kind>`
    # when it is gone by now), e_key (its order key, 0 without one), e_name, e_pid, e_ident, e_host,
    # e_state (live, unsure or stale; damaged counts as live) and e_why.
    entry_state() {
        local LC_ALL=C path="$1/$2"
        e_kind=damaged
        e_key=0
        e_name=""
        e_pid=""
        e_ident=""
        e_host=""
        e_state=live
        e_why=""
        if [[ "$2" =~ $key_re ]]; then e_key="${BASH_REMATCH[1]}"; fi
        if [[ "$2" =~ $entry_re ]]; then
            e_name="${BASH_REMATCH[2]}"
            e_pid="${BASH_REMATCH[3]}"
            e_ident="${BASH_REMATCH[4]}"
            e_host="${BASH_REMATCH[5]}"
            if [[ "$e_key" == 0 ]]; then e_kind=door; else e_kind=ticket; fi
        else
            e_why="its name is not a ticket name"
        fi
        if [[ ! -e "$path" && ! -L "$path" ]]; then
            e_kind="vanished $e_kind"
            return 0
        fi
        if [[ -z "$e_why" ]]; then
            if [[ -L "$path" ]]; then
                e_why="it is a symbolic link"
            elif [[ ! -f "$path" ]]; then
                e_why="it is not a plain file"
            elif [[ -s "$path" ]]; then
                e_why="it is not empty"
            fi
            if [[ -n "$e_why" ]]; then e_kind=damaged; fi
        fi
        if [[ "$e_kind" == damaged ]]; then return 0; fi
        host_here
        if [[ "$e_host" != "$here" ]]; then
            e_state=unsure
            e_why="recorded on host $e_host, not this machine"
            return 0
        fi
        case "$(claimant_state "$e_pid" "$e_ident")" in
            alive) ;;
            gone)
                e_state=stale
                e_why="pid $e_pid is gone or is now another process"
                ;;
            *)
                e_state=unsure
                e_why="pid $e_pid cannot be read"
                ;;
        esac
    }
    # queue_scan claim|status: one full scan into q_base, q_kind, q_key, q_name, q_state and q_why
    # (q_n entries). A claim removes each stale door or ticket with one line and keeps a door that
    # vanished while it scanned; status removes nothing and lists only what is still there.
    q_n=0
    queue_scan() {
        local entry base r
        q_n=0
        [[ -d "$queue" && ! -L "$queue" ]] || return 0
        for entry in "$queue"/* "$queue"/.[!.]* "$queue"/..?*; do
            base="${entry##*/}"
            if [[ ! -e "$entry" && ! -L "$entry" ]]; then
                case "$base" in '*' | '.[!.]*' | '..?*') continue ;; esac
            fi
            entry_state "$queue" "$base"
            case "$e_kind" in
                "vanished door") [[ "$1" == claim ]] || continue ;;
                vanished*) continue ;;
            esac
            if [[ "$1" == claim && "$e_state" == stale ]]; then
                # Only the claim whose unlink removed it says so; a damaged entry never goes.
                r=0
                q_run unlink "$entry" empty || r=$?
                if ((r == 0)); then
                    if [[ "$e_kind" == ticket ]]; then
                        echo "lane-lock: queue: removed the stale ticket of $e_name ($e_why)" >&2
                    else
                        echo "lane-lock: queue: removed the stale door of $e_name ($e_why)" >&2
                    fi
                fi
                if ((r == 0 || r == 3)); then continue; fi
                # Still there: what it is now counts for this scan, so damage seen at the recheck blocks.
                entry_state "$queue" "$base"
                case "$e_kind" in vanished*) continue ;; esac
                [[ "$e_state" != stale ]] || continue
            fi
            q_base[q_n]="$base"
            q_kind[q_n]="$e_kind"
            q_key[q_n]="$e_key"
            q_name[q_n]="$e_name"
            q_state[q_n]="$e_state"
            q_why[q_n]="$e_why"
            q_n=$((q_n + 1))
        done
    }
    # entry_before I J: entry I orders before entry J (key, then the whole name in C order).
    entry_before() {
        local LC_ALL=C
        if ((q_key[$1] != q_key[$2])); then
            if ((q_key[$1] < q_key[$2])); then return 0; fi
            return 1
        fi
        if [[ "${q_base[$1]}" < "${q_base[$2]}" ]]; then return 0; fi
        return 1
    }
    # One look of a ticketed claim: look_head 1 when its ticket is the head, else look_why, and
    # look_door 1 when nothing but a claim entering the queue stands before it.
    door=""
    ticket=""
    ticket_base=""
    queue_look() {
        local i=0 own=-1 ahead=-1 mine=-1
        look_head=0
        look_door=0
        look_why=""
        door_drop
        queue_scan claim
        while ((i < q_n)); do
            if [[ "${q_base[i]}" == "$ticket_base" ]]; then own=$i; fi
            if [[ -n "$door" && "${q_base[i]}" == "${door##*/}" ]]; then mine=$i; fi
            i=$((i + 1))
        done
        if ((own < 0)) || [[ "${q_kind[own]}" != ticket ]]; then
            refuse "the queue ticket of this claim ($ticket) is gone or damaged; nothing was claimed"
        fi
        i=0
        while ((i < q_n)); do
            if ((i != own && i != mine)); then
                case "${q_kind[i]}" in
                    door | "vanished door") look_door=1 ;;
                    ticket | damaged)
                        if entry_before "$i" "$own" && { ((ahead < 0)) || entry_before "$i" "$ahead"; }; then ahead=$i; fi
                        ;;
                esac
            fi
            i=$((i + 1))
        done
        if ((ahead >= 0)); then
            look_door=0
            if [[ "${q_kind[ahead]}" == damaged ]]; then
                look_why="queue: damaged entry $(shown "${q_base[ahead]}") is ahead (${q_why[ahead]}); a human removes it"
            else
                look_why="queue: ${q_name[ahead]} is ahead (waiting $(span $(($(date +%s) - q_key[ahead]))))"
            fi
        elif ((look_door)); then
            look_why="queue: a claim is entering the queue"
        else
            look_head=1
        fi
    }
    # This claim's door goes once its unlink removed it, or it is gone or damaged (no longer its own).
    door_drop() {
        local r=0
        [[ -n "$door" ]] || return 0
        q_run unlink "$door" empty || r=$?
        if settled "$r"; then door=""; fi
    }
    # The ticket of a claim that may wait: door, key, ticket, door gone (the header). Keys stop at 18
    # digits: when a live, unsure or damaged entry already holds the largest one, no ticket can be
    # ordered after it, and the claim waits and tries again on each poll (queue_full).
    queue_full=""
    queue_publish() {
        local LC_ALL=C ident i max=0 top="" key now
        queue_full=""
        [[ ! -L "$queue" ]] || refuse "the queue $queue is a symbolic link, not a directory; no ticket was written"
        mkdir -p "$queue" 2>/dev/null || true
        [[ -d "$queue" && ! -L "$queue" ]] || refuse "the queue $queue is not a directory; no ticket was written"
        ident="$(proc_identity $$ || true)"
        host_here
        if [[ ! "$ident" =~ ^[A-Za-z0-9]{1,64}$ || ! "$here" =~ ^[A-Za-z0-9._-]{1,64}$ ]]; then
            refuse "this claim cannot write its queue ticket: its process identity or the host name cannot be read"
        fi
        if [[ -z "$door" ]]; then
            door="$queue/0+$name+$$+$ident+$here"
            if ! (set -C && : >"$door") 2>/dev/null; then
                door=""
                refuse "this claim could not write its queue door under $queue"
            fi
        fi
        # The keys after the door: one claim scan, which first removes stale entries, so a stale
        # entry never holds the largest key; a damaged or unsure one does, and waits for a human.
        queue_scan claim
        i=0
        while ((i < q_n)); do
            if ((q_key[i] > max)); then
                max="${q_key[i]}"
                top="${q_base[i]}"
            fi
            i=$((i + 1))
        done
        if ((max >= 999999999999999999)); then
            door_drop
            queue_full="queue: no ticket can be ordered after $(shown "$top"), which holds the largest key; a human removes it"
            return 0
        fi
        key=$((max + 1))
        now="$(date +%s)"
        if ((now > key)); then key=$now; fi
        ticket_base="$key+$name+$$+$ident+$here"
        ticket="$queue/$ticket_base"
        if ! (set -C && : >"$ticket") 2>/dev/null; then
            ticket=""
            ticket_base=""
            refuse "this claim could not write its queue ticket under $queue"
        fi
        door_drop
    }
    # proof_parse BASE: a `nextby` name into p_name, p_pid, p_ident, p_host and p_ino (an
    # inode, or `new` for a reservation not yet published).
    proof_parse() {
        local LC_ALL=C
        [[ "$1" =~ $proof_re ]] || return 1
        p_name="${BASH_REMATCH[2]}"
        p_pid="${BASH_REMATCH[3]}"
        p_ident="${BASH_REMATCH[4]}"
        p_host="${BASH_REMATCH[5]}"
        p_ino="${BASH_REMATCH[6]}"
    }
    # next_read: one complete observation of `next` (q_perl read): n_kind empty, manual, auto (a
    # reservation that is still exactly what it published) or opaque, and n_text, the name it holds
    # or, when opaque, why it names nobody.
    next_read() {
        local out
        out="$(q_run read "$next_file" "$nextby")" || out=""
        if [[ "$out" != *" "* ]]; then out="opaque it cannot be read"; fi
        n_kind="${out%% *}"
        n_text="${out#* }"
    }
    # settled CODE: a q_perl unlink or publish outcome after which the entry is no longer this
    # claim's to track (removed, damaged, gone); doubt and any unknown outcome keep it tracked.
    settled() {
        case "$1" in 0 | 2 | 3) return 0 ;; esac
        return 1
    }
    # reservation_end PROOF NAME INODE LINE: empty `next` while it is still that reservation, then
    # remove the proof, which goes only once `next` is emptied or proven to be something else (reclaim
    # 0 or 2), and needs no removal when it is gone (3). On doubt or any unknown outcome the proof
    # stays, so a later pass can still prove the reservation and empty it. Returns 1 when the proof
    # stays. LINE, when set, is printed once `next` was emptied.
    reservation_end() {
        local r=0 u=0
        q_run reclaim "$next_file" "$1" "$2" "$3" || r=$?
        case "$r" in
            3) return 0 ;;
            0 | 2) ;;
            *) return 1 ;;
        esac
        if ((r == 0)) && [[ -n "$4" ]]; then echo "$4" >&2; fi
        q_run unlink "$1" empty || u=$?
        settled "$u"
    }
    # Stale reservations (lead ruling): a proof whose claim is provably gone empties `next` only while
    # `next` is still the very reservation it published. A prepared reservation of a gone claim goes
    # when it is intact; a damaged `nextby` entry stays, and status names it.
    reservation_sweep() {
        local entry base
        [[ -d "$nextby" && ! -L "$nextby" ]] || return 0
        host_here
        for entry in "$nextby"/*; do
            base="${entry##*/}"
            proof_parse "$base" || continue
            [[ "$p_host" == "$here" ]] || continue
            [[ "$(claimant_state "$p_pid" "$p_ident")" == gone ]] || continue
            if [[ "$p_ino" == new ]]; then
                q_run unlink "$entry" prep "$p_name" || true
            elif q_run canon "$entry" empty; then
                reservation_end "$entry" "$p_name" "$p_ino" "lane-lock: queue: emptied next, the reservation of $p_name, whose claim (pid $p_pid) is gone" || true
            fi
        done
    }
    # Whether the head may reserve `next`: absent, a plain empty file, or a reservation of another name.
    next_reservable() {
        next_read
        [[ "$n_kind" == empty || ( "$n_kind" == auto && "$n_text" != "$name" ) ]]
    }
    own_prep=""
    own_proof=""
    own_ino=""
    reserve_ok=0
    # The head reserves `next` while it waits (the header); a reservation it cannot make costs nothing.
    # Only files this claim created itself are its own to remove.
    reserve_next() {
        local prep stamp ino="" r=0
        [[ -n "$ticket_base" ]] || return 0
        next_reservable || return 0
        if [[ -n "$own_proof" ]]; then
            reservation_release
            [[ -z "$own_proof" ]] || return 0
        fi
        [[ -z "$own_prep" && ! -L "$nextby" ]] || return 0
        mkdir -p "$nextby" 2>/dev/null || return 0
        [[ -d "$nextby" && ! -L "$nextby" ]] || return 0
        prep="$nextby/$ticket_base+new"
        stamp="$(date +%Y%m%d%H%M.%S)"
        (set -C && printf '%s\n' "$name" >"$prep") 2>/dev/null || return 0
        own_prep="$prep"
        if touch -t "$stamp" "$prep" 2>/dev/null && ino="$(inode_of "$prep" 2>/dev/null)" &&
            [[ "$ino" =~ ^[1-9][0-9]{0,19}$ ]] && (set -C && : >"$nextby/$ticket_base+$ino") 2>/dev/null; then
            own_proof="$nextby/$ticket_base+$ino"
            own_ino="$ino"
            # One process checks the prepared file against its proof, reads `next` again and renames.
            r=1
            if touch -t "$stamp" "$own_proof" 2>/dev/null; then
                r=0
                q_run publish "$prep" "$own_proof" "$name" "$next_file" "$nextby" || r=$?
            fi
            if ((r == 0)); then
                own_prep=""
                echo "lane-lock: queue: $name is first in the queue; next now names it" >&2
                return 0
            fi
            # An unknown outcome may have published it: the proof and the prepared file stay
            # tracked, and reservation_release settles them.
            settled "$r" || ((r == 1)) || return 0
            if ((r == 3)); then own_prep=""; fi
            # Not published, so the proof proves nothing yet.
            r=0
            q_run unlink "$own_proof" empty || r=$?
            if settled "$r"; then
                own_proof=""
                own_ino=""
            fi
        fi
        if [[ -n "$own_prep" ]]; then
            r=0
            q_run unlink "$own_prep" prep "$name" || r=$?
            if settled "$r"; then own_prep=""; fi
        fi
    }
    # Any end but a won claim, and a won claim whose `next` stays in doubt: this claim's reservation
    # ends (reservation_end) and its own prepared file goes.
    reservation_release() {
        local r=0
        if [[ -n "$own_proof" ]] && reservation_end "$own_proof" "$name" "$own_ino" ""; then
            own_proof=""
            own_ino=""
        fi
        if [[ -n "$own_prep" ]]; then
            q_run unlink "$own_prep" prep "$name" || r=$?
            if settled "$r"; then own_prep=""; fi
        fi
    }
    # cancel-wait: the intact tickets and doors of the cancelled incarnation (name, pid, identity and
    # this host, as its record has them); a damaged entry or a record of another host stays.
    queue_forget() {
        local LC_ALL=C entry base
        [[ -d "$queue" && ! -L "$queue" ]] || return 0
        host_here
        for entry in "$queue"/*; do
            base="${entry##*/}"
            [[ "$base" =~ $entry_re ]] || continue
            [[ "${BASH_REMATCH[2]}" == "$1" && "${BASH_REMATCH[3]}" == "$2" && "${BASH_REMATCH[4]}" == "$3" && "${BASH_REMATCH[5]}" == "$here" ]] || continue
            q_run unlink "$entry" empty || true
        done
    }
    # cancel-wait: the reservation of the cancelled incarnation. Its prepared file goes first, so a
    # claim that is stopped and resumes later cannot publish it; then its proof empties `next` while
    # `next` is still that reservation (reservation_end: on doubt the proof stays).
    reservation_forget() {
        local entry base pass
        [[ -d "$nextby" && ! -L "$nextby" ]] || return 0
        host_here
        for pass in prep proof; do
            for entry in "$nextby"/*; do
                base="${entry##*/}"
                proof_parse "$base" || continue
                [[ "$p_name" == "$1" && "$p_pid" == "$2" && "$p_ident" == "$3" && "$p_host" == "$here" ]] || continue
                if [[ "$p_ino" == new ]]; then
                    if [[ "$pass" == prep ]]; then q_run unlink "$entry" prep "$p_name" || true; fi
                elif [[ "$pass" == proof ]] && q_run canon "$entry" empty; then
                    reservation_end "$entry" "$p_name" "$p_ino" "lane-lock: queue: emptied next, the reservation of the cancelled claim of $p_name (pid $p_pid)" || true
                fi
            done
        done
    }
    # status: damaged `nextby` entries, which nothing removes but a human.
    nextby_status() {
        local entry base why
        if [[ -L "$nextby" ]]; then
            echo "nextby: $nextby is a symbolic link, not a directory"
            return 0
        fi
        if [[ ! -d "$nextby" ]]; then
            if [[ -e "$nextby" ]]; then echo "nextby: $nextby is not a directory"; fi
            return 0
        fi
        for entry in "$nextby"/* "$nextby"/.[!.]* "$nextby"/..?*; do
            base="${entry##*/}"
            [[ -e "$entry" || -L "$entry" ]] || continue
            why=""
            if ! proof_parse "$base"; then
                why="its name is not a reservation name"
            elif [[ -L "$entry" ]]; then
                why="it is a symbolic link"
            elif [[ ! -f "$entry" ]]; then
                why="it is not a plain file"
            elif [[ "$p_ino" != new ]]; then
                [[ ! -s "$entry" ]] || why="it is not empty"
            elif ! q_run canon "$entry" prep "$p_name"; then
                why="it does not hold exactly its name"
            fi
            [[ -z "$why" ]] || echo "nextby: damaged entry $(shown "$base") ($why); a human removes it"
        done
    }
    # status: the queue in order after the holder and `next`.
    queue_status() {
        local pos=0 i best taken="" now state
        if [[ -L "$queue" ]]; then
            echo "queue: $queue is a symbolic link, not a directory"
            return 0
        fi
        if [[ -e "$queue" && ! -d "$queue" ]]; then
            echo "queue: $queue is not a directory"
            return 0
        fi
        queue_scan status
        if ((q_n == 0)); then
            echo "queue: empty"
            return 0
        fi
        now="$(date +%s)"
        while ((pos < q_n)); do
            best=-1
            i=0
            while ((i < q_n)); do
                if [[ "$taken" != *" $i "* ]] && { ((best < 0)) || entry_before "$i" "$best"; }; then best=$i; fi
                i=$((i + 1))
            done
            taken="$taken $best "
            pos=$((pos + 1))
            state="${q_state[best]}"
            case "$state" in
                stale) state="stale (${q_why[best]})" ;;
                unsure) state="live (unsure: ${q_why[best]})" ;;
            esac
            case "${q_kind[best]}" in
                damaged) echo "queue $pos: damaged entry $(shown "${q_base[best]}") (${q_why[best]}); a human removes it" ;;
                door) echo "queue $pos: ${q_name[best]}, entering the queue, $state" ;;
                *) echo "queue $pos: ${q_name[best]}, waiting $(span $((now - q_key[best]))), $state" ;;
            esac
        done
    }
    case "$verb" in
        status)
            if [[ ! -e "$gate" && ! -L "$gate" ]]; then
                echo "gate: free"
                state=0
            else
                if [[ -d "$gate" && ! -L "$gate" ]]; then
                    read_holder
                    echo "gate: $(holder_words)"
                    if [[ -z "$h_name" ]]; then
                        echo "suspect: nobody is recorded as holding it"
                    elif [[ -n "$h_age" ]] && (( h_age > suspect_secs )); then
                        echo "suspect: held longer than $(span "$suspect_secs"); the holder may be gone"
                    fi
                    if [[ -f "$gate/suspect" && ! -L "$gate/suspect" ]]; then cat "$gate/suspect"; fi
                else
                    echo "gate: $gate exists and is not a directory"
                    echo "suspect: not a lock this protocol made"
                fi
                echo "lane-lock does not clear a lock: ask the holder, then the lead or a human removes it by hand"
                state=1
            fi
            next_read
            case "$n_kind" in
                empty) echo "next: none" ;;
                auto) echo "next: $n_text (reserved by the first ticket of the queue)" ;;
                manual) echo "next: $n_text" ;;
                *) echo "next: names no claim ($n_text); it blocks every claim until the lead clears it" ;;
            esac
            queue_status
            nextby_status
            exit "$state"
            ;;
        release)
            trap report_release_failure EXIT
            validate_args
            [[ -e "$gate" || -L "$gate" ]] || refuse "no gate lock is held, nothing to release"
            [[ -d "$gate" && ! -L "$gate" ]] || refuse "$gate is not a lock directory"
            # ANCHORED TO THE DIRECTORY ENTERED HERE, never to the path. A release can stall between
            # its owner check and its removal while the lock is released (by this recipe or by the
            # hand-typed protocol, which takes no part in anything below) and another slice claims
            # the same path. Standing inside the directory it checked, the stalled release meets a
            # directory that is gone: its relative `rm owner` finds nothing and it stops before the
            # path `rmdir`. A tiny window remains and is accepted: between the last identity check
            # and `rmdir`, a gate could be removed and re-made empty, and the claim writes its
            # owner line only after its own `mkdir`.
            cd -P "$gate" 2>/dev/null || refuse "could not enter $gate"
            entered="$(inode_of .)"
            owner_file=owner
            read_holder
            [[ -n "$h_name" ]] || refuse "the gate has no owner line, so it is not provably $name's; lock left intact"
            [[ "$h_name" == "$name" ]] || refuse "the gate is $(holder_words), not $name's; lock left intact"
            extra=""
            for entry in ./* ./.[!.]* ./..?*; do
                [[ -e "$entry" || -L "$entry" ]] || continue
                [[ "${entry##*/}" == owner ]] || extra="$extra ${entry##*/}"
            done
            [[ -z "$extra" ]] || refuse "the gate holds more than its owner line ($extra ); lock left intact"
            # THE RUN CENSUS (#340): every process a gate started under this claim must have ended. An
            # entry of this claim that is pending, malformed or still running, or a census that fails,
            # keeps the lock: the reasons go to <gate>/suspect, and from then on every release refuses
            # on its own until a human clears it (docs/development.md, "The gate process registry").
            # Only an absent registry skips the census: one that is a link, not a directory or not
            # readable is checked, and the check refuses it.
            if [[ -e "$locks/groups" || -L "$locks/groups" ]]; then
                census=0
                verdict="$(perl -e "$4" check "$locks/groups" "$h_line" 2>&1)" || census=$?
                if ((census != 0)); then
                    [[ -n "$verdict" ]] || verdict="suspect: groups: the run census exited with status $census"
                    printf '%s\n' "$verdict" >>suspect
                    refuse "a process this claim started may still run; the lock stays held: $(head -n 1 suspect)"
                fi
            fi
            # The binding of this claim goes while the lock is still held, so no later claim can race
            # it, and a re-claim of the same name in the same second never meets it (#343).
            if [[ -f "$binding_file" && ! -L "$binding_file" && "$(head -n 1 "$binding_file" 2>/dev/null)" == "$h_line" ]]; then
                rm "$binding_file" 2>/dev/null || echo "note: $binding_file could not be removed"
            fi
            err="$(rm owner 2>&1)" || refuse "the owner line could not be removed ($err); the gate this release checked is gone or changed, so nothing else was removed"
            removed_owner="$h_name"
            [[ "$(inode_of "$gate" 2>/dev/null)" == "$entered" ]] || refuse "the owner line is removed, but $gate is no longer the directory this release entered; left alone"
            rmdir "$gate" || refuse "the owner line is removed, but $gate could not be removed"
            echo "lane-lock: released by $name"
            thermal_line release
            ;;
        cancel-wait)
            # Validate first, move second (CANCEL-WAIT above). No signal is sent and no process table is read.
            here="$(hostname 2>/dev/null || true)"
            found=0
            pruned=0
            rec=""
            if [[ -d "$waiting" && ! -L "$waiting" ]]; then
                for dir in "$waiting"/w.??????; do
                    [[ -d "$dir" && ! -L "$dir" ]] || continue
                    # A directory belongs to <name> when a state file of it opens with that name.
                    named=0
                    for state in waiting acquiring cancelled; do
                        [[ -f "$dir/$state" && ! -L "$dir/$state" ]] || continue
                        line="$(head -n 1 "$dir/$state" 2>/dev/null || true)"
                        [[ "${line%% *}" != "$name" ]] || named=1
                    done
                    ((named)) || continue
                    # A well formed record of this host whose process is provably gone is stale in any
                    # state: it is removed and never counted, so it cannot make a live claim ambiguous.
                    if read_record "$dir" && [[ "$r_host" == "$here" && "$(claimant_state "$r_pid" "$r_ident")" == gone ]]; then
                        inc_remove "$dir"
                        pruned=$((pruned + 1))
                        continue
                    fi
                    found=$((found + 1))
                    rec="$dir"
                done
            fi
            if ((found == 0)); then
                if ((pruned > 0)); then
                    echo "lane-lock: the claim of $name is gone ($pruned stale record(s) removed); nothing was cancelled" >&2
                    exit 1
                fi
                refuse "no claim named $name is waiting"
            fi
            ((found == 1)) || refuse "$found claims named $name are waiting; cancel-wait cannot tell which one to stop, and moved nothing"
            read_record "$rec" || refuse "the record of $name in $rec cannot be used ($r_why); left alone"
            [[ "$r_name" == "$name" ]] || refuse "the record in $rec names $r_name, not $name; left alone"
            [[ "$r_host" == "$here" ]] || refuse "the claim of $name was recorded on host $r_host, not on this machine ($here); left alone"
            case "$(claimant_state "$r_pid" "$r_ident")" in
                alive) ;;
                gone)
                    inc_remove "$rec"
                    echo "lane-lock: the claim of $name (pid $r_pid) is gone; its stale record is removed, nothing was cancelled" >&2
                    exit 1
                    ;;
                *) refuse "pid $r_pid of the claim of $name cannot be read, so it is not provably that claim; left alone" ;;
            esac
            read_holder
            [[ "$h_name" != "$name" ]] || refuse "$name holds the gate; cancel-wait never touches a holder"
            case "$r_state" in
                acquiring) refuse "the claim of $name (pid $r_pid) is acquiring now and cannot be cancelled; nothing moved" ;;
                cancelled) refuse "the claim of $name (pid $r_pid) is already cancelled and ending; nothing moved" ;;
            esac
            # THE DECISION: one rename. It succeeds only while the claim is still WAITING.
            state_move "$rec" waiting cancelled || refuse "the claim of $name is no longer waiting, or its state conflicts (it began to acquire, or ended); nothing was cancelled"
            tries=10
            while [[ -d "$rec" ]] && ((tries-- > 0)); do
                if [[ "$(claimant_state "$r_pid" "$r_ident")" == gone ]]; then
                    inc_remove "$rec"
                    break
                fi
                sleep 1
            done
            # Its own exit removed its ticket and reservation; a claim that has not ended cannot take
            # the lock, so they go too rather than hold the queue and `next`.
            queue_forget "$r_name" "$r_pid" "$r_ident"
            reservation_forget "$r_name" "$r_pid" "$r_ident"
            if [[ -d "$rec" ]]; then
                echo "lane-lock: cancel decided for $name, but pid $r_pid has not ended after 10 s; it cannot take the lock" >&2
                exit 1
            fi
            echo "lane-lock: cancelled the waiting claim of $name (pid $r_pid); it will not claim"
            ;;
        claim)
            thermal_settings
            disk_floor lane-lock "$locks"
            mkdir -p "$locks"
            start="$(date +%s)"
            vanished=0
            attempt=0
            # The incarnation of a waiting claim goes with the claim, on every way out; TERM, INT and HUP
            # are exits so that it does (SIGKILL leaves a stale one, which cancel-wait consumes).
            # So do its door, ticket and reservation (THE QUEUE).
            claim_cleanup() {
                local status=$?
                inc_remove "$inc"
                reservation_release
                door_drop
                if [[ -n "$ticket" ]]; then q_run unlink "$ticket" empty || true; fi
                exit "$status"
            }
            trap claim_cleanup EXIT
            trap 'exit 143' TERM
            trap 'exit 130' INT
            trap 'exit 129' HUP
            while :; do
                if ((attempt++ > 0)); then
                    disk_floor lane-lock "$locks"
                    wait_leave
                fi
                reservation_sweep
                if ((wait > 0)) && [[ -z "$ticket" ]]; then queue_publish; fi
                head_ok=0
                look_door=0
                look_why=""
                if [[ -n "$ticket" ]]; then
                    queue_look
                    if ((look_head)); then queue_look; fi
                    head_ok=$look_head
                fi
                next_read
                why=""
                if [[ "$n_kind" == manual && "$n_text" == "$name" ]]; then
                    admitted=1
                elif [[ "$n_kind" == opaque ]]; then
                    admitted=0
                    look_door=0
                    why="queue: next names no claim ($n_text); the lead clears it"
                elif [[ -n "$queue_full" ]]; then
                    admitted=0
                    why="$queue_full"
                elif [[ "$n_kind" != empty && "$n_text" != "$name" && ( -z "$ticket" || "$n_kind" == manual ) ]]; then
                    admitted=0
                    look_door=0
                    why="queue: next is $n_text, not $name"
                elif [[ -n "$ticket" ]] && ((head_ok == 0)); then
                    admitted=0
                    why="$look_why"
                else
                    admitted=1
                fi
                if ((admitted)); then
                    look_door=0
                    # The cool-down: the queue lets this name through and the gate is free, so this is
                    # the moment the box is measured (see THERMAL). After a sleep the pass starts over,
                    # which re-checks the disk, leaves WAITING and looks at the queue and the gate again.
                    if ((cooled == 0)) && [[ ! -e "$gate" && ! -L "$gate" ]]; then
                        reserve_ok=$head_ok
                        cool_down
                        reserve_ok=0
                        if ((cool_slept)); then continue; fi
                    fi
                    # A standing gate is held and is not asked about: a `mkdir` that is not atomic reports
                    # success for it. Two claimants can still both pass this look and both `mkdir`; the
                    # exclusive owner create picks one, and the other reads it like any holder.
                    made=skip
                    if [[ ! -e "$gate" && ! -L "$gate" ]]; then
                        if err="$(mkdir "$gate" 2>&1)"; then made=yes; else made=no; fi
                    fi
                    if [[ "$made" == yes ]] && claim_owner; then
                        if [[ -n "$ticket" ]]; then q_run unlink "$ticket" empty || true; fi
                        ticket=""
                        # A `next` naming this claim is emptied. Unless that is proven (emptied, or
                        # naming another), its own reservation keeps its proof, and its exit or a
                        # later claim's sweep empties it.
                        cleared=0
                        q_run clear "$next_file" "$name" || cleared=$?
                        case "$cleared" in 0 | 2) reservation_release ;; esac
                        echo "lane-lock: claimed by $name"
                        thermal_line claim
                        bind_claim
                        next_read
                        case "$n_kind" in
                            empty) ;;
                            auto) echo "note: $next_file holds the queue's reservation of $n_text; the queue empties it once that claim ends" ;;
                            opaque) echo "note: $next_file names no claim ($n_text); the lead clears it" ;;
                            *) echo "note: $next_file still names $n_text; the lead clears it" ;;
                        esac
                        echo "bind runs to this claim: export AE_LANE_CLAIM=$name"
                        exit 0
                    fi
                    if [[ ! -e "$gate" && ! -L "$gate" ]]; then
                        [[ "$made" != no ]] || refuse "could not create $gate: $err"
                        # Released between the look or `mkdir` and the owner create: the lock is free, try again.
                        (( ++vanished <= 5 )) || refuse "$gate keeps vanishing under this claim"
                        continue
                    fi
                    if [[ -d "$gate" && ! -L "$gate" ]]; then
                        read_holder
                        [[ "$h_name" != "$name" ]] || refuse "$name already holds the gate ($h_line); release it first, or this is another session on the same name"
                        why="gate $(holder_words)"
                    else
                        why="$gate exists and is not a directory"
                    fi
                    # The head waits behind a holder: it reserves `next` (THE QUEUE).
                    if ((head_ok)); then reserve_next; fi
                fi
                left=$(( wait - ($(date +%s) - start) ))
                if (( left <= 0 )); then
                    echo "lane-lock: not claimed: $why" >&2
                    exit 1
                fi
                wait_register
                echo "lane-lock: waiting, ${left}s left: $why" >&2
                # A claim entering the queue stands for milliseconds: look again after a second.
                step=$poll
                if ((look_door)); then step=1; fi
                if (( left < step )); then nap "$left"; else nap "$step"; fi
            done
            ;;
    esac
'''

# ── Version ──────────────────────────────────────────────────────────

# Show current version. Since slice Z3 the crate is the ONLY place a version
# word lives — the wrapper that held the other half of the pair is deleted.
version:
    @awk '/^\[/ { in_package = ($0 == "[package]") } in_package && /^version = "/ { gsub(/^version = "|"$/, ""); print; exit }' Cargo.toml

# Restore a previously interrupted CalVer bump from durable backups.
bump-recover:
    #!/usr/bin/env bash
    set -euo pipefail
    RECOVERY_DIR=".ae-bump-recovery"
    paths=(Cargo.toml Cargo.lock)
    staged=()
    if [[ ! -d "$RECOVERY_DIR" ]]; then
        echo "Error: ${RECOVERY_DIR} is not present; nothing to recover" >&2
        exit 1
    fi
    if [[ ! -f "$RECOVERY_DIR/backups-ready" ]]; then
        echo "Error: ${RECOVERY_DIR}/backups-ready is missing; marker retained and live files unchanged" >&2
        exit 1
    fi

    cleanup() {
        local status="$?"
        local restore_tmp
        for restore_tmp in "${staged[@]}"; do
            if [[ -n "$restore_tmp" && -e "$restore_tmp" ]] && ! rm -f "$restore_tmp"; then
                status=1
            fi
        done
        return "$status"
    }
    trap cleanup EXIT

    for index in "${!paths[@]}"; do
        path="${paths[$index]}"
        name="${path##*/}"
        backup="$RECOVERY_DIR/${name}.orig"
        if [[ ! -f "$backup" ]]; then
            echo "Error: missing ${backup}; marker retained and live files unchanged" >&2
            exit 1
        fi
        if ! restore_tmp="$(mktemp "${path}.bump-recover.XXXXXX")"; then
            echo "Error: could not stage ${path}; marker retained and live files unchanged" >&2
            exit 1
        fi
        staged+=("$restore_tmp")
        if ! cp -p "$backup" "$restore_tmp"; then
            echo "Error: could not stage ${path}; marker retained and live files unchanged" >&2
            exit 1
        fi
        if ! cmp -s "$restore_tmp" "$backup"; then
            echo "Error: staged restore verification failed for ${path}; marker retained and live files unchanged" >&2
            exit 1
        fi
    done

    for index in "${!paths[@]}"; do
        path="${paths[$index]}"
        if ! mv "${staged[$index]}" "$path"; then
            echo "Error: could not restore ${path}; marker retained" >&2
            exit 1
        fi
    done

    if ! rm -rf "$RECOVERY_DIR"; then
        echo "Error: restored files but could not remove ${RECOVERY_DIR}; marker retained" >&2
        exit 1
    fi
    trap - EXIT

# Compute next release version using SemVer-compatible CalVer: YYYY.M.N.
# The sequence is tag-derived, so a stale working tree version cannot cause a
# duplicate publication. Version files use durable backups and recover-or-refuse
# publication; stdout remains the VERSION-only contract for just release.
#
# Z3: it owns Cargo.toml and Cargo.lock, and nothing else. There is no second
# version word to move in step — `ae-entry` was deleted with the rest of the
# product's bash, and with it the whole class of "the pair disagrees" failure.
bump:
    #!/usr/bin/env bash
    set -euo pipefail
    RECOVERY_DIR=".ae-bump-recovery"
    if [[ -e "$RECOVERY_DIR" ]]; then
        echo "Error: stale ${RECOVERY_DIR} exists; recover before starting another bump." >&2
        echo "run just bump-recover." >&2
        exit 1
    fi

    YEAR_MONTH="$(date -u +%Y).$((10#$(date -u +%m)))"
    TAG_PREFIX="v${YEAR_MONTH}."
    TAG_RE="^v${YEAR_MONTH//./\\.}\.([0-9]+)$"
    MAX=0
    while IFS= read -r tag; do
        if [[ "$tag" =~ $TAG_RE ]]; then
            sequence="${BASH_REMATCH[1]}"
            if ((10#$sequence > MAX)); then
                MAX=$((10#$sequence))
            fi
        fi
    done < <(git tag --list "${TAG_PREFIX}*")

    VERSION="${YEAR_MONTH}.$((MAX + 1))"
    TAG="v${VERSION}"
    if git show-ref --verify --quiet "refs/tags/${TAG}"; then
        echo "Error: release tag ${TAG} already exists" >&2
        exit 1
    fi

    TMP_DIR="$(mktemp -d .ae-bump.XXXXXX)"
    if ! mkdir "$RECOVERY_DIR"; then
        rm -rf "$TMP_DIR"
        echo "Error: could not create ${RECOVERY_DIR}" >&2
        exit 1
    fi

    recover() {
        local path name restore_tmp recovery_rc=0
        if [[ ! -f "$RECOVERY_DIR/backups-ready" ]]; then
            rm -f "$RECOVERY_DIR"/*.orig "$RECOVERY_DIR"/*.orig.tmp.* "$RECOVERY_DIR"/backups-ready.tmp.* || true
            return 0
        fi
        for path in Cargo.toml Cargo.lock; do
            name="${path##*/}"
            if [[ ! -f "$RECOVERY_DIR/${name}.orig" ]]; then
                recovery_rc=1
                continue
            fi
            restore_tmp="$RECOVERY_DIR/${name}.restore.$$"
            if ! cp -p "$RECOVERY_DIR/${name}.orig" "$restore_tmp" ||
                ! mv "$restore_tmp" "$path"; then
                rm -f "$restore_tmp" || true
                recovery_rc=1
            fi
        done
        return "$recovery_rc"
    }
    cleanup() {
        local status="$?"
        local recovery_status=0
        # An interrupted or failed publication restores every backed-up file
        # before either temporary data or the durable recovery marker is removed.
        if [[ "${BUMP_PUBLISHED:-0}" != 1 ]]; then
            recover || recovery_status="$?"
        fi
        rm -rf "$TMP_DIR" || recovery_status=1
        if ((recovery_status == 0)); then
            rm -rf "$RECOVERY_DIR" || recovery_status=1
        fi
        if ((recovery_status != 0)); then
            echo "Error: bump recovery failed; ${RECOVERY_DIR} retained for manual recovery" >&2
            return "$recovery_status"
        fi
        return "$status"
    }
    trap cleanup EXIT
    backup_files() {
        local path name backup_tmp
        for path in Cargo.toml Cargo.lock; do
            name="${path##*/}"
            backup_tmp="$RECOVERY_DIR/${name}.orig.tmp.$$"
            cp -p "$path" "$backup_tmp"
            mv "$backup_tmp" "$RECOVERY_DIR/${name}.orig"
        done
        for path in Cargo.toml Cargo.lock; do
            name="${path##*/}"
            if ! cmp -s "$RECOVERY_DIR/${name}.orig" "$path"; then
                echo "Error: backup verification failed for ${path}" >&2
                return 1
            fi
        done
        : >"$RECOVERY_DIR/backups-ready.tmp.$$"
        mv "$RECOVERY_DIR/backups-ready.tmp.$$" "$RECOVERY_DIR/backups-ready"
    }
    backup_files
    for path in Cargo.toml Cargo.lock; do
        name="${path##*/}"
        cp -p "$path" "$TMP_DIR/$name"
    done

    cp -p "$TMP_DIR/Cargo.toml" "$TMP_DIR/Cargo.toml.next"
    awk -v version="$VERSION" '
        !done && /^version = "/ { print "version = \"" version "\""; done=1; next }
        { print }
    ' "$TMP_DIR/Cargo.toml" >"$TMP_DIR/Cargo.toml.next"
    mv "$TMP_DIR/Cargo.toml.next" "$TMP_DIR/Cargo.toml"
    cp -p "$TMP_DIR/Cargo.lock" "$TMP_DIR/Cargo.lock.next"
    awk -v version="$VERSION" '
        function flush(    i, name, source, versions, replaced) {
            if (n == 0) return
            name = ""
            source = 0
            versions = 0
            for (i = 1; i <= n; i++) {
                if (lines[i] == "name = \"ae\"") name = "ae"
                if (lines[i] ~ /^source = /) source = 1
                if (lines[i] ~ /^version = "/) versions++
            }
            if (name == "ae" && !source) {
                roots++
                if (versions != 1) invalid = 1
                if (roots == 1) {
                    replaced = 0
                    for (i = 1; i <= n; i++) {
                        if (!replaced && lines[i] ~ /^version = "/) {
                            print "version = \"" version "\""
                            replaced = 1
                        } else {
                            print lines[i]
                        }
                    }
                    if (!replaced) invalid = 1
                } else {
                    for (i = 1; i <= n; i++) print lines[i]
                }
            } else {
                for (i = 1; i <= n; i++) print lines[i]
            }
            delete lines
            n = 0
        }
        /^\[\[package\]\]$/ {
            flush()
            lines[++n] = $0
            next
        }
        { lines[++n] = $0 }
        END {
            flush()
            if (roots != 1 || invalid) exit 1
        }
    ' "$TMP_DIR/Cargo.lock" >"$TMP_DIR/Cargo.lock.next"
    mv "$TMP_DIR/Cargo.lock.next" "$TMP_DIR/Cargo.lock"

    grep -q '^version = "'"$VERSION"'"$' "$TMP_DIR/Cargo.toml"
    awk -v version="$VERSION" '
        function flush(    i, name, source) {
            if (n == 0) return
            name = ""
            source = 0
            for (i = 1; i <= n; i++) {
                if (lines[i] == "name = \"ae\"") name = "ae"
                if (lines[i] ~ /^source = /) source = 1
            }
            if (name == "ae" && !source) {
                roots++
                for (i = 1; i <= n; i++) {
                    if (lines[i] == "version = \"" version "\"") matches++
                }
            }
            delete lines
            n = 0
        }
        /^\[\[package\]\]$/ {
            flush()
            lines[++n] = $0
            next
        }
        { lines[++n] = $0 }
        END {
            flush()
            exit !(roots == 1 && matches == 1)
        }
    ' "$TMP_DIR/Cargo.lock"

    for path in Cargo.toml Cargo.lock; do
        name="${path##*/}"
        if ! mv "$TMP_DIR/$name" "$path"; then
            echo "Error: could not publish ${path}; recover-or-refuse marker retained if recovery fails" >&2
            exit 1
        fi
    done
    BUMP_PUBLISHED=1
    trap - EXIT
    rm -rf "$TMP_DIR" "$RECOVERY_DIR"
    printf '%s\n' "$VERSION"

# ── Changelog ────────────────────────────────────────────────────────

# The commits git-cliff must not see: every commit reachable from HEAD that is NOT on the
# first-parent chain — the work commits a merge absorbed. WHY THIS EXISTS: git-cliff
# cannot express a first-parent walk. No `--first-parent` flag and no `[git]` key in
# v2.13.1 or current main, source grep `first_parent|first-parent|simplify_first` = 0 hits
# in both tarballs, and libgit2's simplify_first_parent is never called. The exact
# complement is computed here with git and handed to git-cliff through its own supported
# `--skip-commit`, which matches FULL 40-char ids. Re-verify the negative with:
#   curl -fsSL https://github.com/orhun/git-cliff/archive/refs/tags/v2.13.1.tar.gz | tar -xz
#   grep -rniE 'first_parent|first-parent|simplify_first' git-cliff-2.13.1/   # 0 hits
#
# The anchor is HEAD, the same universe a range-less git-cliff walk uses. NEVER `--all`:
# that reaches unmerged branches, so the output would depend on which worktree branches
# happen to exist on the machine and would differ run to run.
#
# Failure is LOUD, never short. A missing sha silently turns absorbed work back into
# changelog entries that still look normal, so the list is reconciled against two
# independent rev-list counts, every token must be a full-length lowercase hex sha, and
# the list is bounded before anything is printed.
_cliff-skip:
    #!/usr/bin/env bash
    set -euo pipefail

    # comm is the SET difference, not a rev-list reachability exclusion: `--not <chain>`
    # excludes the chain's whole ancestry, which already contains every absorbed commit.
    all=$(git rev-list HEAD)
    chain=$(git rev-list --first-parent HEAD)
    skip=$(comm -23 <(printf '%s\n' "$all" | sort) <(printf '%s\n' "$chain" | sort) | tr '\n' ' ')

    expected=$(( $(git rev-list HEAD | wc -l) - $(git rev-list --first-parent HEAD | wc -l) ))
    have=$(printf '%s' "$skip" | wc -w | tr -d '[:space:]')
    if [ "$have" -ne "$expected" ]; then
        echo "error: changelog skip list is short: $have of $expected off-chain commits" >&2
        exit 1
    fi
    for sha in $skip; do
        if [ "${#sha}" -ne 40 ]; then
            echo "error: changelog skip list holds a non-40-char sha: $sha" >&2
            exit 1
        fi
        case "$sha" in
            *[!0-9a-f]*) echo "error: changelog skip list holds a non-hex sha: $sha" >&2; exit 1 ;;
        esac
    done
    if [ "${#skip}" -gt 65536 ]; then
        echo "error: changelog skip list is ${#skip} bytes, past the 64KiB bound" >&2
        exit 1
    fi
    printf '%s\n' "$skip"

# The ONE owner of the text-to-argv boundary, and the ONE place `git-cliff` generates a
# changelog in this file — tests/it/gate.rs asserts both structurally, so a direct call
# added anywhere else fails by construction. `set --` prepends the skip flag and its UNQUOTED
# values to the caller's own argv: N shas become N argv entries, and an empty list adds no
# flag at all. A quoted crossing (one joined argument, silently ignored by git-cliff) is the
# failure the boundary test executes these recipes to refuse. Why the list exists and what
# keeps it complete: `_cliff-skip` above.
#
# The skip list comes through `nest_capture` and git-cliff is exec'd, so a TERM from just reaches
# whichever of the two runs (#345).
_cliff-run +args:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    nest_capture skip just _cliff-skip
    if [ -n "$skip" ]; then
        set -- --skip-commit $skip "$@"
    fi
    exec git-cliff "$@"

# Generate full CHANGELOG.md from git history (skip list: `_cliff-skip`; boundary: `_cliff-run`)
changelog:
    just _cliff-run -o CHANGELOG.md

# ── Release ──────────────────────────────────────────────────────────

# THE WHOLE RELEASE HAPPENS HERE, on this machine: `just bundles` builds and
# proves both platform halves locally, and `gh release create` attaches them.
#
# THE ORDER IS THE SAFETY PROPERTY. Everything that can refuse — a dirty tree,
# a gh account without push rights, a missing cross toolchain — refuses in the
# pre-flight, before the bump writes a version file and long before a tag
# exists. Everything that can fail expensively — the gates, the bundles —
# happens before the tag too. A release that dies after `git push --tags` has
# published a version with no assets behind it, which is the half-done state
# this ordering exists to prevent.

# Full release pipeline: check → release-proof (hp whole suite + Mac subset) → rust-deny → bump → bundles → smoke → changelog → tag → gh release
# Usage: just release
release:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ BUILD_HOST }}
    {{ NEST }}
    {{ DETACHED }}
    {{ DISKFREE }}

    release_tool_pin() {
        local tool="$1" pin="$2" path="$3" remedy="$4" output name have
        shift 4
        if [[ -z "$path" ]]; then
            have="<missing>"
            path="<not on PATH>"
        elif [[ -z "$1" ]]; then
            have="<version probe command not on PATH>"
        elif output="$("$@" --version 2>&1)"; then
            read -r name have _ <<< "$output"
            if [[ "$name" == "$tool" && "$have" == "$pin" ]]; then
                return 0
            fi
            have="${output%%$'\n'*}"
            have="${have:-<no version output>}"
        else
            have="<version probe failed: ${output%%$'\n'*}>"
        fi
        printf 'release: refused: %s found %s at %s, want %s\n       %s\n' "$tool" "$have" "$path" "$pin" "$remedy" >&2
        return 1
    }

    release_cargo_tool_path() {
        local cargo_home="${CARGO_HOME:-$HOME/.cargo}" bin path
        [[ "$cargo_home" == /* ]] || cargo_home="$(pwd -P)/$cargo_home"
        bin="${cargo_home%/}/bin"
        path="${PATH-}"
        # Cargo prepends CARGO_HOME/bin only if it is absent from PATH.
        case ":$path:" in
            *":$bin:"*|*":$bin/:"*) ;;
            *) path="$bin:$path" ;;
        esac
        PATH="$path" type -P "cargo-$1"
    }

    # Check the tools the local release recipes run. The pin inventory guard in
    # tests/it/gate/release_tool_pins.rs requires a decision for each new pin.
    dev_tool_remedy="Run just rust-setup, or remove a shadowing copy (for example, from Homebrew) from PATH."
    just_remedy="Install just {{ JUST_VERSION }} and put it first on PATH before rerunning release."
    running_just={{ quote(just_executable()) }}
    path_just="$(type -P "just" || true)"
    release_tool_pin "just" "{{ JUST_VERSION }}" "$running_just" "$just_remedy" "$running_just"
    if [[ "$path_just" != "$running_just" ]]; then
        release_tool_pin "just" "{{ JUST_VERSION }}" "$path_just" "$just_remedy" "$path_just"
    fi
    cliff="$(type -P "git-cliff" || true)"
    release_tool_pin "git-cliff" "{{ GIT_CLIFF_VERSION }}" "$cliff" "$dev_tool_remedy" "$cliff"
    cargo_launcher="$(type -P "cargo" || true)"
    release_tool_pin "cargo-deny" "{{ DENY_VERSION }}" "$(release_cargo_tool_path deny || true)" "$dev_tool_remedy" "$cargo_launcher" "deny"
    release_tool_pin "cargo-nextest" "{{ NEXTEST_VERSION }}" "$(release_cargo_tool_path nextest || true)" "$dev_tool_remedy" "$cargo_launcher" "nextest"
    taplo="$(type -P "taplo" || true)"
    release_tool_pin "taplo" "{{ TAPLO_VERSION }}" "$taplo" "$dev_tool_remedy" "$taplo"

    # THE DISK FLOOR also precedes anything claimed, fetched or written: a release that
    # runs out of disk mid-way stops after its claim and leaves a suspect lane lock. It refuses when
    # the checkout's or cargo's volume has less than AE_LANE_MIN_FREE_GIB (default 20) free.
    disk_floor release

    # Pre-flight: clean working tree (staged, unstaged, AND untracked)
    if ! git diff --quiet HEAD || [ -n "$(git ls-files --others --exclude-standard)" ]; then
        echo "Error: uncommitted or untracked changes" >&2; exit 1
    fi

    # THE BRANCH IS A PRE-FLIGHT QUESTION, not a late one. It used to be asked
    # after the bump, the compile, the bundles, the badge rewrite and the
    # changelog — so a release started on a feature branch mutated Cargo.toml,
    # Cargo.lock, README.md, docs/index.md and CHANGELOG.md, built two bundles,
    # and only then refused, leaving a half-mutated worktree to clean up by
    # hand. Nothing above this line has written anything.
    BRANCH=$(git rev-parse --abbrev-ref HEAD)
    if [ "$BRANCH" != "{{default_branch}}" ]; then
        echo "Error: releases must be from {{default_branch}} (currently on $BRANCH)" >&2; exit 1
    fi

    # PUBLICATION RIGHTS, PROVED BEFORE ANYTHING IS IRREVERSIBLE. Now that the
    # release is built and attached from here, `gh` is a hard prerequisite
    # rather than the best-effort afterthought it was when a runner published.
    #
    # `.permissions.push` is ASKED OF THE API, never inferred from a successful
    # login: an account can be authenticated, hold the `repo` scope, and still
    # have pull-only rights on this repository — which is the exact state this
    # laptop is in when the wrong one of two logged-in accounts is active.
    command -v gh >/dev/null 2>&1 || { echo "Error: gh is required to publish a release" >&2; exit 1; }
    gh auth status >/dev/null 2>&1 || { echo "Error: gh is not authenticated — gh auth login" >&2; exit 1; }
    REPO=$(gh repo view --json nameWithOwner -q .nameWithOwner)
    [ -n "$REPO" ] || { echo "Error: gh cannot resolve this repository" >&2; exit 1; }
    PUSH=$(gh api "repos/$REPO" --jq .permissions.push)
    if [ "$PUSH" != "true" ]; then
        echo "Error: the active gh account cannot push to $REPO (permissions.push=$PUSH)" >&2
        echo "       gh auth status            # which account is active" >&2
        echo "       gh auth switch --hostname github.com --user <account>" >&2
        exit 1
    fi

    # The cross toolchain `just bundles` links the Linux half with, checked in
    # the same breath and for the same reason: it is present or it is not, and
    # discovering that after the tag is pushed helps nobody.
    command -v {{ RUST_MUSL_CC }} >/dev/null 2>&1 || {
        echo "Error: {{ RUST_MUSL_CC }} not found — the linux-x86_64-musl bundle cannot be linked." >&2
        echo "       brew install messense/macos-cross-toolchains/x86_64-unknown-linux-musl" >&2
        exit 1
    }

    # The smoke of the built release binary below is bounded, so the bound must
    # exist before anything is built: a hung `ae` must not hang the release.
    smoke_timeout="$(command -v timeout || command -v gtimeout || true)"
    [ -n "$smoke_timeout" ] || {
        echo "Error: the release smoke needs timeout (GNU coreutils; gtimeout on a Mac with brew coreutils)" >&2
        exit 1
    }

    # The hp that vouches for the whole suite is a pre-flight question too: without a usable
    # AE_RELEASE_HP and AE_RELEASE_HP_ROOT the release refuses here, before the fetch.
    {{ PROOF }}
    proof_destination || proof_refuse "$proof_why"

    git fetch {{GIT_REMOTE}} --tags
    git pull {{GIT_REMOTE}} {{default_branch}} --rebase

    # Gate 1: Quality
    nest just check

    # Gate 2: Tests on two machines. The hp runs the WHOLE suite on exactly this commit and
    # writes its receipt; this Mac runs only the boundary subset. The proof recipe checks the
    # receipt over ssh and checks for a fresh local subset receipt. With hp=run and no hp receipt
    # yet, it starts the hp whole run and runs the subset beside it if needed. It never falls
    # back to the whole suite here (docs/development.md, "Release proof"). The identity it
    # proves is snapshotted now, after the rebase, and named to it. Without an hp whole receipt,
    # the hp's merge gate on a whole-green base may prove it instead (proof B). The proof hands its
    # one canonical `Release proof:` line over in a file, so its progress stays live on stdout;
    # the line is checked here, before anything is written, and goes into the new CHANGELOG.md
    # entry and the release notes below.
    proof_identity || proof_refuse "$proof_why"
    proof_head="$id_head"
    proof_tree="$id_tree"
    proof_record="$(mktemp)"
    proof_status=0
    nest just release-proof "expect=$proof_head:$proof_tree" hp=run "record=$proof_record" || proof_status=$?
    # The record is exactly one canonical line and its LF, at most 2048 bytes (the longest line names
    # six repeated tests of at most 256 bytes each); an (A) line names
    # exactly the tree proved here. The canonical grammar is ASCII, so its length plus the LF must
    # equal the file's byte count: bash drops a NUL from the text, never from that count.
    proof_text=""
    proof_size=0
    if [[ -f "$proof_record" && ! -L "$proof_record" ]]; then
        proof_size="$(wc -c <"$proof_record" | tr -d ' ')" || proof_size=0
        if ((proof_size <= 2048)); then
            proof_text="$(cat "$proof_record" && printf x)" || proof_text=""
        fi
    fi
    rm -f "$proof_record"
    ((proof_status == 0)) || exit "$proof_status"
    proof_text="${proof_text%x}"
    proof_lf=$'\n'
    proof_line="${proof_text%"$proof_lf"}"
    if [[ "$proof_line" == "$proof_text" || "$proof_line" == *"$proof_lf"* ]]; then
        proof_refuse "release-proof handed over no record of exactly one LF-terminated line"
    fi
    proof_line_kind "$proof_line" || proof_refuse "release-proof handed over no canonical proof line: '$proof_line'"
    if ((${#proof_line} + 1 != proof_size)); then
        proof_refuse "the proof record holds $proof_size bytes, not the $((${#proof_line} + 1)) of its one line"
    fi
    if [[ "$proof_kind" == whole && "$proof_line_tree" != "$proof_tree" ]]; then
        proof_refuse "the proof line names tree $proof_line_tree, not the proved tree $proof_tree"
    fi

    # Gate 3: Supply chain on every release; advisory DB needs network, so offline refuses before the version is written.
    nest just rust-deny

    # The last identity recheck: the tree the proof vouched for must still be the clean
    # checkout, on the same HEAD, when the version is written.
    proof_same "$proof_head" "$proof_tree" || proof_refuse "$proof_why after rust-deny; the release stops before bump"

    # Version
    nest_capture VERSION just bump
    echo "Releasing v$VERSION"
    # Re-parse and compile after bump before any changelog or tag publication.
    detached cargo check --locked

    # The separate fuzz lock must carry the bump too, and it must before any gate step
    # below reads it: the bump changed the ae version that lock records, and
    # `rust-fuzz-check` runs `--locked`, so it refuses a lock that still records the
    # replaced version. Any refresh failure stops here under errexit, even if cargo
    # wrote a valid-looking partial update.
    detached cargo metadata --manifest-path fuzz/Cargo.toml --format-version 1 >/dev/null

    fuzz_delta="$(git diff --no-ext-diff --no-color --numstat -- fuzz/Cargo.lock)"
    # Compare all bytes, allowing only this ae version. A failed git show also
    # yields a mismatch and refuses; process-substitution errors cannot pass.
    if [ "$fuzz_delta" != $'1\t1\tfuzz/Cargo.lock' ] || ! cmp -s fuzz/Cargo.lock <(git show HEAD:fuzz/Cargo.lock | awk -v version="$VERSION" '
        /^\[\[package\]\]$/ { ae = 0 }
        /^name = "ae"$/ { ae = 1 }
        ae && /^version = / { $0 = "version = \"" version "\""; ae = 0 }
        { print }
    '); then
        echo "Error: fuzz/Cargo.lock must change only the ae version to $VERSION" >&2
        exit 1
    fi

    # The release proof vouched for nextest on the pre-bump tree and for nothing else. Every
    # other step of the gate runs here, on the tree the release will publish: the bump changed
    # the version every crate and doc test sees, so a break only the bump causes shows now,
    # before the bundles, not after the tag.
    nest just rust-fmt-check
    nest just rust-lint
    nest just rust-fuzz-check
    # The doctests, sized as the lane sizes them. A private TMPDIR and TMUX_TMPDIR
    # and no inherited TMUX keep them off the live tmux server, as the lane does.
    # `nest` runs the function in a forked shell, as the `( )` it replaces did, so the
    # sizing exports never reach the bundles below; a `( )` would leave its cargo running
    # after a TERM (#345).
    doc_dir="$(mktemp -d)"
    release_doctests() {
        {{ SIZING }}
        size_counts
        size_say "release doctests"
        detached env -u TMUX -u TMUX_PANE TMPDIR="$doc_dir" TMUX_TMPDIR="$doc_dir" nice -n 10 cargo test --doc --locked --all-features -- --test-threads "$NEXTEST_TEST_THREADS"
    }
    nest release_doctests || {
        doc_status=$?
        rm -rf "$doc_dir"
        ((nest_signal == 0)) || exit "$doc_status"
        echo "Error: the doctests failed on the bumped tree" >&2
        exit 1
    }
    rm -rf "$doc_dir"

    # Gate 4: the artifacts themselves. Both platform halves and the
    # release-level SHA256SUMS, built and proven HERE — this is what the release
    # gate guards. It runs BEFORE the tag deliberately: a failed
    # cross build or a musl binary that is not static costs a `git checkout` of
    # two version files, not an orphan tag with nothing behind it.
    nest just bundles

    # THE SMOKE of the binary the bundle carries (the native one, the half this
    # machine can run): it answers --version with the version just bumped to, and
    # `doctor` runs to its end, each inside a 10 s bound. `doctor` runs in a scratch
    # home with no config, so it exits 1 with a finding of its own; the smoke asks
    # only that it RAN: status 0 or 1. A timeout (124), a signal or a missing
    # binary refuses the release before the tag.
    binary="target/{{ RUST_NATIVE_TARGET }}/release/ae"
    smoke_dir="$(mktemp -d)"
    smoke_out="$("$smoke_timeout" 10 "$binary" --version 2>&1)" || smoke_out="(no answer within 10 s or a failure)"
    smoke_line="${smoke_out%%$'\n'*}"
    if [ "$smoke_line" != "ae $VERSION" ]; then
        rm -rf "$smoke_dir"
        echo "Error: smoke: the version probe of $binary printed '$smoke_line', want 'ae $VERSION'" >&2
        exit 1
    fi
    smoke_status=0
    nest env -u TMUX -u TMUX_PANE HOME="$smoke_dir" AE_HOME="$smoke_dir/state" CONFIG_FILE="$smoke_dir/config" TMUX_TMPDIR="$smoke_dir" \
        "$smoke_timeout" 10 "$binary" doctor >"$smoke_dir/health.out" 2>&1 || smoke_status=$?
    if ((nest_signal)); then
        rm -rf "$smoke_dir"
        exit "$smoke_status"
    fi
    if [ "$smoke_status" -gt 1 ]; then
        cat "$smoke_dir/health.out" >&2
        rm -rf "$smoke_dir"
        echo "Error: smoke: the health probe of $binary ended with status $smoke_status (124 is the 10 s bound), want 0 or 1" >&2
        exit 1
    fi
    rm -rf "$smoke_dir"
    echo "==> smoke: $binary answered both probes within 10 s"

    # Update the release badges.
    sed_i() {
        local f="$1"; shift
        cp -p "$f" "$f.tmp.$$" || return 1
        sed "$@" "$f" > "$f.tmp.$$" && mv "$f.tmp.$$" "$f" || { rm -f "$f.tmp.$$"; return 1; }
    }
    replace_badge_line() {
        local file="$1" pre_pattern="$2" prior_pattern="$3" post_line="$4" label="$5" source_pattern
        if grep -Eq "$pre_pattern" "$file"; then
            source_pattern="$pre_pattern"
        elif grep -Eq "$prior_pattern" "$file"; then
            source_pattern="$prior_pattern"
        else
            echo "Error: ${label} has no known pre-release or prior-release badge line" >&2
            exit 1
        fi
        sed_i "$file" -E -e "s@${source_pattern}@${post_line}@"
        if ! grep -Fxq "$post_line" "$file"; then
            echo "Error: ${label} did not become its expected release badge line" >&2
            exit 1
        fi
    }
    README_VERSION_PRE='^!\[Version: [0-9]+\.[0-9]+\.[0-9]+ untagged/pre-release\]\(https://img\.shields\.io/badge/version-[0-9]+\.[0-9]+\.[0-9]+%20untagged%2Fpre--release-blue\.svg\)$'
    README_VERSION_PRIOR='^\[!\[Release: [0-9]+\.[0-9]+\.[0-9]+\]\(https://img\.shields\.io/badge/release-[0-9]+\.[0-9]+\.[0-9]+-blue\.svg\)\]\(https://github\.com/clemens33/ae/releases\)$'
    README_VERSION_POST="[![Release: $VERSION](https://img.shields.io/badge/release-$VERSION-blue.svg)](https://github.com/clemens33/ae/releases)"
    README_INSTALL_PRE='^\[!\[Install\]\(https://img\.shields\.io/badge/install-checkout%20install-orange\.svg\)\]\(#install\)$'
    README_INSTALL_PRIOR='^\[!\[Install: curl \| bash\]\(https://img\.shields\.io/badge/install-curl%20%7C%20bash-orange\.svg\)\]\(#install\)$'
    README_INSTALL_POST='[![Install: curl | bash](https://img.shields.io/badge/install-curl%20%7C%20bash-orange.svg)](#install)'
    INDEX_VERSION_PRE="$README_VERSION_PRE"
    INDEX_VERSION_PRIOR="$README_VERSION_PRIOR"
    INDEX_VERSION_POST="$README_VERSION_POST"
    replace_badge_line README.md "$README_VERSION_PRE" "$README_VERSION_PRIOR" "$README_VERSION_POST" "README version"
    replace_badge_line README.md "$README_INSTALL_PRE" "$README_INSTALL_PRIOR" "$README_INSTALL_POST" "README Install"
    replace_badge_line docs/index.md "$INDEX_VERSION_PRE" "$INDEX_VERSION_PRIOR" "$INDEX_VERSION_POST" "docs/index version"
    if grep -En 'untagged/pre-release|checkout%20install|checkout install' README.md docs/index.md >&2; then
        echo "Error: pre-release badge or checkout-install prose remains; edit it deliberately before tagging" >&2
        exit 1
    fi
    # Generate changelog. The skip list, its WHY and its guards: `_cliff-skip`; the
    # text-to-argv boundary owner (and the proofs over it): `_cliff-run`.
    TAG="v$VERSION"
    nest just _cliff-run --tag "$TAG" -o CHANGELOG.md
    nest_capture RELEASE_BODY just _cliff-run --tag "$TAG" --unreleased --strip header
    RELEASE_BODY="${RELEASE_BODY:-Release $TAG}"
    # THE PROOF LINE: right below the one `## [$TAG] - ` heading, which must be the file's first
    # entry heading, and the only `Release proof:` line of that entry. `release-proof` (B) reads a
    # bump's marker exactly there, from the bump commit's own CHANGELOG.md, so the next full
    # regeneration cannot erase it. The notes open with it too.
    cp -p CHANGELOG.md "CHANGELOG.md.proof.$$"
    if ! awk -v heading="## [$TAG] - " -v line="$proof_line" '
        /^## \[/ { entries++; inside = (entries == 1); if (entries == 1 && index($0, heading) != 1) bad = 1 }
        inside && /^Release proof:/ { bad = 1 }
        index($0, heading) == 1 { found++; print; print line; next }
        { print }
        END { if (found != 1 || bad) exit 3 }' CHANGELOG.md >"CHANGELOG.md.proof.$$"; then
        rm -f "CHANGELOG.md.proof.$$"
        echo "Error: CHANGELOG.md does not open with exactly one ## [$TAG] entry free of Release proof: lines for the release proof line" >&2
        exit 1
    fi
    mv "CHANGELOG.md.proof.$$" CHANGELOG.md
    RELEASE_BODY="$proof_line"$'\n\n'"$RELEASE_BODY"

    # THE BUMP PROOF. The release proof is evidence about the PRE-BUMP tree, so the
    # release must show the bump left it alone: every tracked path that differs from
    # HEAD, and so every path the commit below would carry, is one of the six
    # version paths. A build script, a formatter or a changelog tool that touched
    # anything else stops the release here, by name, before the commit and the tag.
    version_paths=(Cargo.toml Cargo.lock fuzz/Cargo.lock README.md docs/index.md CHANGELOG.md)
    stray=""
    while IFS= read -r -d '' changed; do
        allowed=0
        for path in "${version_paths[@]}"; do
            [ "$changed" != "$path" ] || allowed=1
        done
        [ "$allowed" = 1 ] || stray="$stray $changed"
    done < <(git diff --name-only -z HEAD)
    if [ -n "$stray" ]; then
        echo "Error: the release changed paths outside the version files:$stray" >&2
        exit 1
    fi

    # Commit
    git add CHANGELOG.md
    git add -u
    git diff --cached --quiet || git commit -m "chore(release): $TAG"

    # EVERYTHING THE PUBLICATION NEEDS IS PREPARED BEFORE ANYTHING IS PUSHED.
    # A missing asset or an unwritable notes file must fail while the only state
    # is local. The notes go beside the assets rather than into a mktemp: `dist`
    # already exists and is writable at this point, and leaving the file there
    # means a manual retry has the exact body this run would have published.
    NOTES_FILE="dist/RELEASE_NOTES.md"
    printf '%s\n' "$RELEASE_BODY" > "$NOTES_FILE"
    ASSETS=(
        "dist/ae-$VERSION-darwin-arm64.tar.gz"
        "dist/ae-$VERSION-linux-x86_64-musl.tar.gz"
        dist/SHA256SUMS
    )
    for asset in "${ASSETS[@]}"; do
        [ -f "$asset" ] || { echo "Error: $asset is missing — just bundles did not produce it" >&2; exit 1; }
    done

    # THE REMOTE TAG IS CREATED BY THE RELEASE, NEVER PUSHED AHEAD OF IT. A
    # `git push <tag>` that succeeds and a `gh release create` that then fails
    # publishes a version with nothing behind it — `install` resolves the latest
    # release, finds no SHA256SUMS, and the advertised one-liner is broken for
    # everyone until a human notices. `gh release create --target` creates the
    # tag object and the release in ONE API call, so the failure mode is "no
    # remote tag" instead of "tag with no assets". The local tag is still made
    # first: `just bump` derives the next sequence from local tags and git-cliff
    # is asked for `--tag "$TAG"`, so it has to exist here either way.
    #
    # The BRANCH is pushed first because the tag has to name a commit the remote
    # already has. If the publication then fails, main carries a release commit
    # with no release — visible, recoverable, and the retry line is printed.
    git tag "$TAG"
    git push {{GIT_REMOTE}} {{default_branch}}
    SHA=$(git rev-parse "$TAG^{commit}")

    # A re-run after a partial failure meets an existing release object. Upload
    # into it rather than refusing — the shape the publish job used, for the
    # same reason.
    publish() {
        if gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
            gh release upload "$TAG" "${ASSETS[@]}" --clobber -R "$REPO" && gh release edit "$TAG" -R "$REPO" --latest
        else
            # --latest pins make_latest explicitly: without it GitHub sorts by commit date.
            gh release create "$TAG" "${ASSETS[@]}" \
                -R "$REPO" \
                --target "$SHA" \
                --title "ae $VERSION" \
                --notes-file "$NOTES_FILE" \
                --latest
        fi
    }
    if ! publish; then
        echo "Error: publishing $TAG failed. The commit is pushed; the tag is LOCAL only." >&2
        echo "       Nothing is published, so nothing is broken for installers. Retry with:" >&2
        echo "       gh release create $TAG ${ASSETS[*]} -R $REPO --target $SHA --title 'ae $VERSION' --notes-file $NOTES_FILE --latest" >&2
        exit 1
    fi

    echo "Released $TAG"

# THE RELEASE PROOF (docs/development.md, "Release proof"): the tests of a release run on two
# machines, and each one runs what only it can.
#
# 1. The hp ran the WHOLE suite: a green `just test` on exactly this commit, whose gate-receipt
#    (`.local/gate-receipts/<tree hash>` in the hp's main checkout) says so. This recipe reads
#    that receipt over ssh, bounded to 30 s, and checks it strictly: the grammar, the tree and
#    HEAD of this clean checkout, Cargo.lock, the toolchain pin, rustc, the pinned nextest, a
#    host that answered as the one the receipt names and that is not this Mac, and an age of
#    at most 24 h with at most 300 s of clock skew.
# 2. This Mac proves the boundary subset with a fresh matching local Mac receipt or runs
#    `just test-macos`.
#
# (B) When the hp has no whole receipt for this tree, the MERGE-GATE PROOF (`MERGE_PROOF`) may
# stand in for it: the hp's merge-gate receipt for exactly this tree, measured from the newest
# whole-green ancestor, whose whole receipt is at most 24 h old, with at most one canonical release
# bump in between. It prints one `Release proof: hp merge gate on base <W>, whole receipt age <s>s,
# not selected: <N> of <M>` line. Proof (A), the whole receipt, is always tried first, and an
# extant whole receipt that fails its checks still refuses.
#
# (C) `cluster=<job>:<uid>` takes the Linux half from the CLUSTER PROOF instead (`CLUSTER`): the
# whole green run of one Kubernetes Job, read live from the Kubernetes API, judged by this tree's
# verifier and checked like the hp receipt. It never asks the hp, refuses while `CLUSTER_PROOF` is
# off, and prints `Release proof: cluster whole receipt of <tree>, job <job>`. `cluster-check=`
# reads and judges the same evidence, on or off, prints it, and writes no record and no file.
# Neither combines with `hp=run` or AE_RELEASE_HP=local. On a MacBook that refuses builds these two
# are the only admitted entries (`BUILD_HOST_ADMIT`), under a held lane claim.
#
# With `hp=run` (the release passes it) and neither proof, the two halves run
# at the same time when needed: HP_LEG's hp_parallel starts the hp whole run, checks the local
# receipt and runs the subset on a miss. Then this recipe checks the hp receipt as above.
#
# The checkout must be clean and stay on the same HEAD and tree while the hp is asked and while
# the subset runs. Any doubt is one `release-proof: refused:` line and exit 1. Nothing falls
# back to the whole suite on the Mac. AE_RELEASE_HP=local is the HUMAN-ONLY override for a
# release without the hp: a DEVIATION line, then a fresh local receipt of this tree vouches, or
# the whole `just test` runs here. Agents never set it.
#
# Every proof ends with one canonical `Release proof: …` line (`proof_line_kind`); `record=<file>`
# also writes it to that file, which `just release` reads into the new CHANGELOG.md entry and the
# release notes. The progress lines stay on stdout as they happen.

# Prove the hp whole suite (or its merge gate) plus the Mac subset for this clean commit (AE_RELEASE_HP, AE_RELEASE_HP_ROOT)
release-proof *args:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ BUILD_HOST_ADMIT }}
    {{ NEST }}
    {{ DETACHED }}
    {{ RECEIPT }}
    {{ RECEIPT_INVENTORY }}
    {{ PROOF }}
    {{ MAC_RECEIPT }}
    {{ MERGE_PROOF }}
    {{ CLUSTER }}
    proof_nextest_pin="{{ NEXTEST_VERSION }}"
    expect=""
    hp_run=no
    record=""
    cluster=""
    cluster_mode=""
    for arg in "$@"; do
        case "$arg" in
            expect=*) expect="${arg#expect=}" ;;
            hp=run) hp_run=yes ;;
            record=?*) record="${arg#record=}" ;;
            cluster=* | cluster-check=*)
                [[ -z "$cluster_mode" ]] || proof_refuse "name one cluster= or cluster-check= selection, not two"
                cluster_mode=proof
                [[ "$arg" == cluster=* ]] || cluster_mode=check
                cluster="${arg#*=}"
                ;;
            *) proof_refuse "unknown argument '$arg' (usage: just release-proof [expect=<head>:<tree>] [hp=run] [record=<file>] [cluster=<job>:<uid> | cluster-check=<job>:<uid>])" ;;
        esac
    done
    if [[ -n "$cluster_mode" ]]; then
        # The cluster route (`CLUSTER`) never asks the hp, and each conflict refuses before any call.
        cluster_select "$cluster"
        [[ "$hp_run" == no ]] || proof_refuse "hp=run asks the hp: it does not combine with a cluster selection"
        [[ "${AE_RELEASE_HP:-}" != local ]] || proof_refuse "AE_RELEASE_HP=local is the human-only override of the hp route: it does not combine with a cluster selection"
        if [[ "$cluster_mode" == check && -n "$record" ]]; then proof_refuse "cluster-check= is evidence only and writes no record="; fi
        if [[ "$cluster_mode" == proof && "{{ CLUSTER_PROOF }}" != on ]]; then
            proof_refuse "the cluster proof is off (CLUSTER_PROOF): cluster-check= reports a job as evidence only"
        fi
        if [[ "$build_host_marked" == yes ]] && ! cluster_claimed; then
            build_host_refuse "release-proof on this MacBook builds the cluster verifier only under a held lane claim: $cluster_why"
        fi
    elif [[ "$build_host_marked" == yes ]]; then
        build_host_refuse "release-proof on this MacBook admits only cluster= or cluster-check=, under a held lane claim"
    else
        proof_destination || proof_refuse "$proof_why"
    fi
    proof_identity || proof_refuse "$proof_why"
    head="$id_head"
    tree="$id_tree"
    if [[ -n "$expect" && "$expect" != "$head:$tree" ]]; then
        proof_refuse "this checkout is $head:$tree, not the $expect the release named"
    fi
    echo "release-proof: clean tree $tree at HEAD $head"
    # The repeats of a subset that ran here come from the lane's own record, so a receipt that
    # could not be written never hides them.
    mac_subset_repeats() {
        receipt_repeats "{{ REPEAT_RECORD }}" subset "$head" "$tree" || proof_refuse "$receipt_why"
        mac_repeated="$receipt_repeated"
        mac_repeats_ok
    }

    if [[ -n "$cluster_mode" ]]; then
        reply_dir="$(mktemp -d)"
        trap 'status=$?; rm -rf "$reply_dir"; exit "$status"' EXIT
        cluster_dir="$reply_dir"
        mac_reused=no
        # The cluster line names no repeated tests, so this proof takes no Mac subset that needed
        # them (`mac_repeats_ok`).
        mac_repeated=""
        proof=cluster
        # The verifier build (owner ruling D57 on the MacBook): sized and at nice 10, in a forked
        # shell through `nest`, so the sizing exports never reach the Mac half.
        cluster_run() {
            {{ SIZING }}
            size_counts
            size_say "release-proof cluster verifier"
            detached nice -n 10 cargo run --locked --quiet --example cluster_proof -- verify "$@"
        }
        cluster_prove
        proof_same "$head" "$tree" || proof_refuse "$proof_why while the cluster proof was verified"
        echo "release-proof: the cluster ran the whole suite green on this tree $((age / 60)) min ago: job $cluster_job, Pod $cluster_pod, node $cluster_fact_node_name"
        if [[ "$cluster_mode" == check ]]; then
            echo "release-proof: evidence only, not a release proof: cluster job $cluster_job for tree $tree"
            exit 0
        fi
        if ! mac_receipt_reuse; then
            echo "release-proof: running the Mac boundary subset, just test-macos"
            nest just test-macos || proof_refuse "the Mac boundary subset failed"
            proof_same "$head" "$tree" || proof_refuse "$proof_why while the Mac subset ran"
            mac_subset_repeats
        fi
        # The canonical line appears only once the Mac half, the audit and the record are done, so
        # no refusal prints it.
        proof_line="Release proof: cluster whole receipt of $tree, job $cluster_job"
        cluster_audit
        proof_record_write
        echo "release-proof: $proof_line"
        if [[ "$mac_reused" == yes ]]; then
            echo "release-proof: ok: the cluster ran the whole suite and the Mac receipt proves the boundary subset, on HEAD $head"
        else
            echo "release-proof: ok: the cluster ran the whole suite and this Mac the boundary subset, on HEAD $head"
        fi
        exit 0
    fi

    if [[ "$AE_RELEASE_HP" == local ]]; then
        echo "release-proof: DEVIATION: whole suite on this Mac, no hp proof (AE_RELEASE_HP=local, the human-only override)"
        local_root="$(receipt_root "$(git rev-parse --git-common-dir 2>/dev/null || true)")" || proof_refuse "not inside a git checkout"
        if receipt_match "$local_root/.local/gate-receipts/$tree"; then
            [[ -z "$r_repeated_tests" ]] || proof_refuse "the whole receipt on this Mac names repeated tests (${r_repeated_tests//;/, }), and the DEVIATION line cannot: a release on this Mac alone needs a run without repeats"
            echo "release-proof: a whole green just test on this Mac vouches for this tree ($((receipt_age / 60)) min ago): no tests run"
        else
            echo "release-proof: no local receipt matches ($receipt_why): running the whole gate, just test"
            nest just test || proof_refuse "the whole gate failed on this Mac"
            receipt_repeats "{{ REPEAT_RECORD }}" whole "$head" "$tree" || proof_refuse "$receipt_why"
            [[ -z "$receipt_repeated" ]] || proof_refuse "the whole gate on this Mac repeated ${receipt_repeated//;/, }, and the DEVIATION line cannot name it: a release on this Mac alone needs a run without repeats"
        fi
        proof_same "$head" "$tree" || proof_refuse "$proof_why while the whole Mac gate ran"
        proof_line="Release proof: DEVIATION, whole suite on this Mac (AE_RELEASE_HP=local)"
        echo "release-proof: $proof_line"
        proof_record_write
        echo "release-proof: ok: DEVIATION, the whole suite ran on this Mac for HEAD $head"
        exit 0
    fi

    bound="$(command -v timeout || command -v gtimeout || true)"
    [[ -n "$bound" ]] || proof_refuse "the hp query needs timeout (GNU coreutils; gtimeout on a Mac with brew coreutils)"
    reply_dir="$(mktemp -d)"
    trap 'status=$?; rm -rf "$reply_dir"; exit "$status"' EXIT
    echo "release-proof: asking $AE_RELEASE_HP for the receipt of tree $tree"
    hp_query() {
        status=0
        "$bound" 30 ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$AE_RELEASE_HP" \
            "hostname -s; head -c 8193 $AE_RELEASE_HP_ROOT/.local/gate-receipts/$tree" \
            >"$reply_dir/reply" 2>"$reply_dir/err" || status=$?
    }
    hp_query
    parallel=no
    mac_reused=no
    mac_repeated=""
    hp_repeated=""
    proof=whole
    if ((status != 0)); then
        # No whole receipt could be read: proof (B), when the hp positively has none and its
        # merge gate vouches for this tree. Anything else goes on as without (B).
        query_status=$status
        if [[ "$query_status" != 124 && "$query_status" != 255 ]]; then
            echo "release-proof: the hp handed over no whole receipt for tree $tree: trying its merge-gate receipt"
            if merge_proof; then
                proof=merge
            else
                echo "release-proof: no merge-gate proof: $merge_why"
            fi
        fi
        status=$query_status
    fi
    if [[ "$proof" == whole ]] && ((status != 0)); then
        # With hp=run (the release passes it), a receipt the hp provably does not have yet is
        # made now: hp_parallel starts the hp whole run before proving the Mac subset.
        # A timeout or an unreachable hp still refuses, and so does anything the missing-only
        # check on the hp cannot prove absent.
        if [[ "$hp_run" == yes && "$status" != 124 && "$status" != 255 ]]; then
            parallel=yes
        else
            sed 's/^/release-proof: ssh: /' "$reply_dir/err" >&2
            case "$status" in
                124) proof_refuse "the hp did not answer within 30 s" ;;
                255) proof_refuse "ssh could not reach $AE_RELEASE_HP (exit 255)" ;;
                *) proof_refuse "the hp has no readable receipt for tree $tree under $AE_RELEASE_HP_ROOT (exit $status): run a whole green just test there on HEAD $head" ;;
            esac
        fi
    fi
    if [[ "$parallel" == yes ]]; then
        {{ HP_LEG }}
        hp_parallel
        hp_query
        if ((status != 0)); then
            sed 's/^/release-proof: ssh: /' "$reply_dir/err" >&2
            proof_refuse "the hp leg ended green, but its receipt for tree $tree cannot be read (exit $status)"
        fi
    fi
    if [[ "$proof" == whole ]]; then
        hp_host="$(head -n 1 "$reply_dir/reply")"
        tail -n +2 "$reply_dir/reply" >"$reply_dir/receipt"
        host_re='^[A-Za-z0-9][A-Za-z0-9.-]*$'
        [[ "$hp_host" =~ $host_re ]] || proof_refuse "the hp answered no plain host name on its first line"
        size="$(wc -c <"$reply_dir/receipt" | tr -d ' ')"
        ((size <= 8192)) || proof_refuse "the hp receipt is larger than 8192 bytes"
        proof_linux_receipt "$reply_dir/receipt" hp "$hp_host"
        proof_same "$head" "$tree" || proof_refuse "$proof_why while the hp was asked"
        hp_repeated="$r_repeated_tests"
        echo "release-proof: the hp ($r_host) ran the whole suite green on this tree $((age / 60)) min ago${hp_repeated:+, after repeats of ${hp_repeated//;/, }}"
    else
        proof_same "$head" "$tree" || proof_refuse "$proof_why while the hp was asked"
        echo "release-proof: the hp ($merge_host) ran the merge gate on this tree $((merge_gate_age / 60)) min ago, measured from $merge_base_commit"
    fi
    if [[ "$parallel" == no ]] && ! mac_receipt_reuse; then
        echo "release-proof: running the Mac boundary subset, just test-macos"
        nest just test-macos || proof_refuse "the Mac boundary subset failed"
        proof_same "$head" "$tree" || proof_refuse "$proof_why while the Mac subset ran"
        mac_subset_repeats
    fi
    # Both halves are known now: a whole line names every repeated test of either one.
    [[ "$proof" == merge ]] || proof_line_whole "$tree" "$hp_repeated" "$mac_repeated"
    echo "release-proof: $proof_line"
    proof_record_write
    if [[ "$proof" == merge && "$mac_reused" == yes ]]; then
        echo "release-proof: ok: the hp merge gate on a whole-green base and the Mac receipt prove this tree, on HEAD $head"
    elif [[ "$proof" == merge ]]; then
        echo "release-proof: ok: the hp merge gate on a whole-green base and this Mac the boundary subset, on HEAD $head"
    elif [[ "$mac_reused" == yes ]]; then
        echo "release-proof: ok: the hp ran the whole suite and the Mac receipt proves the boundary subset, on HEAD $head"
    elif [[ "$parallel" == yes ]]; then
        echo "release-proof: ok: the hp ran the whole suite and this Mac the boundary subset at the same time, on HEAD $head"
    else
        echo "release-proof: ok: the hp ran the whole suite and this Mac the boundary subset, on HEAD $head"
    fi

# RELEASE STEPS FROM A DIRECTORY, for a release whose tests and bundles were made on other machines. Neither recipe
# compiles, pushes, tags or publishes, and neither asks who filled the directory: THE DIRECTORY IS TRUSTED INPUT. Whoever
# calls them has authenticated where its bytes came from; the recipes prove only that the bytes fit this exact commit. So
# a directory alone never authorizes a publication.
#
# `release-prepare proof=<dir>` makes the release commit B, the one child of the clean HEAD P, in a private worktree that it
# creates and removes. The checkout keeps its HEAD, index and files, so a concurrent writer is never overwritten and never
# committed. B ends on the new local branch release-candidate-v<version>, whose creation is the last step and lets one of two
# concurrent preparations win. The notes carry the commit id in their name, dist/RELEASE_NOTES-<B>.md, so the loser never
# touches the notes of the winner; notes that exist are never replaced or removed. The directory holds
# `suite/receipt` (the whole-suite receipt) and `mac/receipt` (the Mac boundary receipt) of P, each beside a `host` file
# with the plain name of the machine it was fetched from. The checks are those of `release-proof`, proof (A): strict
# grammar, the tree and HEAD of P, Cargo.lock, the toolchain pin, the subset manifest, the pinned nextest, the named host,
# which is not this machine, and 24 h. Every fact comes from the files of P, not from tools of this machine. The fuzz lock
# gets the transform the release already compares against; the locked fuzz check on B proves it. `merge_bump`
# then accepts B as a canonical bump, or no branch is made.

# Write the release commit from the receipts in a directory; no build, no push, no tag (proof=<absolute dir>)
release-prepare *args:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    {{ RECEIPT }}
    {{ PROOF }}
    {{ MAC_RECEIPT }}
    {{ MERGE_PROOF }}
    refuse() { echo "release-prepare: refused: $*" >&2; exit 1; }
    [[ $# == 1 && "$1" == proof=/* ]] || refuse "usage: just release-prepare proof=<absolute dir>"
    dir="${1#proof=}"
    cliff="$(type -P "git-cliff" || true)"
    # The exit status counts too: a probe that fails may still print the right text.
    [[ -n "$cliff" ]] && cliff_says="$("$cliff" --version 2>/dev/null)" && [[ "$cliff_says" == "git-cliff {{ GIT_CLIFF_VERSION }}" ]] ||
        refuse "git-cliff {{ GIT_CLIFF_VERSION }} is not first on PATH, or it does not answer"
    proof_identity || refuse "$proof_why"
    head="$id_head"
    tree="$id_tree"
    top="$(git rev-parse --show-toplevel)" || refuse "git names no checkout"
    version_paths=(CHANGELOG.md Cargo.lock Cargo.toml README.md docs/index.md fuzz/Cargo.lock)
    reply_dir="$(mktemp -d)" || refuse "no temporary directory can be made"
    work_root=""
    work=""
    # The worktree is this recipe's own: its six files go back, then a plain removal succeeds. A refused one is kept and named.
    clean_up() {
        local status=$?
        cd "$top" || true
        if [[ -n "$work" ]]; then
            git -C "$work" restore --source=HEAD --staged --worktree -- "${version_paths[@]}" || true
            git worktree remove "$work" || echo "release-prepare: the private worktree $work stays: look at it, then remove it" >&2
        fi
        rm -rf "$reply_dir" || true
        [[ -z "$work_root" ]] || rmdir "$work_root" 2>/dev/null || true
        exit "$status"
    }
    trap clean_up EXIT
    git fetch {{GIT_REMOTE}} --tags || refuse "the tags of {{GIT_REMOTE}} cannot be fetched"
    work_root="$(mktemp -d)" || refuse "no temporary directory can be made"
    physical="$(cd -P -- "$work_root" && pwd -P)" || refuse "the temporary directory cannot be entered"
    work_root="$physical" # the name git lists
    git worktree add -q --detach "$work_root/tree" "$head" || refuse "the private worktree cannot be created"
    work="$work_root/tree"
    cd "$work"
    # Every path is a plain file in P, so a write below never follows a link.
    modes="$(git ls-tree HEAD -- "${version_paths[@]}")" || refuse "git cannot list the version files"
    modes="$(printf '%s\n' "$modes" | awk '{ print $1, $2, $4 }' | env LC_ALL=C sort)"
    [[ "$modes" == "$(printf '100644 blob %s\n' "${version_paths[@]}" | env LC_ALL=C sort)" ]] || refuse "a version file is missing or is not a plain file"
    receipt_fact host || refuse "this machine has no readable host name"
    here="$fact"
    # prepare_host <half>: the machine name beside a receipt, in $there
    prepare_host() {
        local re='^[A-Za-z0-9][A-Za-z0-9.-]*$'
        [[ -f "$dir/$1/host" && ! -L "$dir/$1/host" ]] || refuse "$dir/$1/host is missing"
        there="$(head -c 256 "$dir/$1/host")"
        [[ "$there" =~ $re ]] || refuse "$dir/$1/host holds no plain host name"
        [[ "$there" != "$here" ]] || refuse "the $1 receipt was written on this machine"
    }
    # prepare_same <half> <key...>: each receipt value equals the fact of this checkout
    prepare_same() {
        local half="$1" key name
        shift
        for key in "$@"; do
            receipt_fact "$key" || refuse "$receipt_why"
            name="r_$key"
            [[ "${!name}" == "$fact" ]] || refuse "the $half receipt names another $key"
        done
        [[ "$r_host" == "$there" ]] || refuse "the $half receipt was written on $r_host, not on $there"
    }
    prepare_age() { # <half> <seconds it may lie in the future>
        local age
        age=$(($(date -u +%s) - $(receipt_epoch "$r_time")))
        ((age >= -$2)) || refuse "the $1 receipt is dated in the future"
        ((age <= 86400)) || refuse "the $1 receipt is older than 24 h"
    }
    channel="$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)"
    prepare_host suite
    [[ -f "$dir/suite/receipt" && ! -L "$dir/suite/receipt" ]] && head -c 8193 "$dir/suite/receipt" >"$reply_dir/suite" || refuse "$dir/suite/receipt cannot be read"
    (($(wc -c <"$reply_dir/suite") <= 8192)) || refuse "the suite receipt is larger than 8192 bytes"
    receipt_parse "$reply_dir/suite" || refuse "the suite receipt is $receipt_why"
    suite_repeated="$r_repeated_tests"
    prepare_same suite tree head lock_hash toolchain_pin
    [[ "$r_nextest" == "cargo-nextest {{ NEXTEST_VERSION }}" || "$r_nextest" == "cargo-nextest {{ NEXTEST_VERSION }} "* ]] || refuse "the suite receipt names another nextest than the pin"
    [[ -n "$channel" && "$r_rustc" == "rustc $channel "* ]] || refuse "the suite receipt names another rustc than the pin"
    prepare_age suite 300
    prepare_host mac
    [[ -f "$dir/mac/receipt" && ! -L "$dir/mac/receipt" ]] && head -c 8193 "$dir/mac/receipt" >"$reply_dir/mac" || refuse "$dir/mac/receipt cannot be read"
    mac_receipt_parse "$reply_dir/mac" || refuse "the mac receipt is $receipt_why"
    prepare_same mac tree head toolchain_pin subset_hash
    [[ "$r_arch" == arm64 ]] || refuse "the mac receipt names another architecture"
    prepare_age mac 0
    proof_line_whole "$tree" "$suite_repeated" "$r_repeated_tests"
    proof_line_kind "$proof_line" || refuse "the proof line is not canonical"

    old="$(just version)" || refuse "the version of $head cannot be read"
    nest_capture VERSION just bump || refuse "just bump failed"
    tag="v$VERSION"
    candidate="release-candidate-$tag"
    ! git show-ref --verify --quiet "refs/heads/$candidate" || refuse "the branch $candidate already exists"
    awk -v version="$VERSION" '
        /^\[\[package\]\]$/ { ae = 0 }
        /^name = "ae"$/ { ae = 1 }
        ae && /^version = / { $0 = "version = \"" version "\""; ae = 0 }
        { print }' fuzz/Cargo.lock >"$reply_dir/fuzz" && cat "$reply_dir/fuzz" >fuzz/Cargo.lock || refuse "fuzz/Cargo.lock cannot be rewritten"
    for path in README.md docs/index.md; do
        awk -v old="[![Release: $old](https://img.shields.io/badge/release-$old-blue.svg)](https://github.com/clemens33/ae/releases)" \
            -v new="[![Release: $VERSION](https://img.shields.io/badge/release-$VERSION-blue.svg)](https://github.com/clemens33/ae/releases)" '
            $0 == old { $0 = new; n++ }
            { print }
            END { if (n != 1) exit 3 }' "$path" >"$reply_dir/page" || refuse "$path does not hold exactly one release badge of $old"
        cat "$reply_dir/page" >"$path" || refuse "$path cannot be rewritten"
    done
    nest just _cliff-run --tag "$tag" -o CHANGELOG.md || refuse "git-cliff did not write the changelog"
    nest_capture notes just _cliff-run --tag "$tag" --unreleased --strip header || refuse "git-cliff did not write the notes"
    awk -v heading="## [$tag] - " -v line="$proof_line" '
        /^## \[/ { entries++; inside = (entries == 1); if (entries == 1 && index($0, heading) != 1) bad = 1 }
        inside && /^Release proof:/ { bad = 1 }
        index($0, heading) == 1 { found++; print; print line; next }
        { print }
        END { if (found != 1 || bad) exit 3 }' CHANGELOG.md >"$reply_dir/log" || refuse "CHANGELOG.md does not open with one clean $tag entry"
    # THE HISTORY STAYS BYTE FOR BYTE. The generator rebuilds the whole file, knows no proof line and may word an old entry
    # anew, so only its first entry is taken and everything else comes from P. A heading of P that the generator no longer
    # finds means that it read another history, for example without the tags: that refuses.
    git cat-file blob "$head:CHANGELOG.md" >"$reply_dir/log_before" || refuse "git cannot read the changelog of $head"
    awk 'NR == FNR { if (/^## \[/) seen[$0] = 1; next }
        /^## \[/ && !($0 in seen) { exit 3 }' "$reply_dir/log" "$reply_dir/log_before" || refuse "git-cliff lost a heading that the changelog of $head carries"
    at="$(awk '/^## \[/ { print NR; exit }' "$reply_dir/log_before")" || refuse "the changelog of $head cannot be read"
    [[ -n "$at" ]] || refuse "the changelog of $head has no entry"
    {
        head -n "$((at - 1))" "$reply_dir/log_before" &&
            awk '/^## \[/ { n++ } n == 1 { print } n > 1 { exit }' "$reply_dir/log" &&
            tail -n "+$at" "$reply_dir/log_before"
    } >CHANGELOG.md || refuse "CHANGELOG.md cannot be written"
    git add -- "${version_paths[@]}" || refuse "git cannot stage the version files"
    # The exact index before the commit: six plain files changed, nothing unstaged, nothing untracked.
    staged="$(git diff --cached --no-renames --raw HEAD)" || refuse "git cannot list the index"
    staged="$(printf '%s\n' "$staged" | awk -F '\t' '{ split($1, f, " "); print f[1], f[2], f[5], $2 }' | env LC_ALL=C sort)"
    [[ "$staged" == "$(printf ':100644 100644 M %s\n' "${version_paths[@]}" | env LC_ALL=C sort)" ]] || refuse "the index does not hold exactly the six version files"
    git diff --quiet || refuse "a tracked file changed beside the index"
    stray="$(git ls-files --others --exclude-standard)" || refuse "git cannot list untracked files"
    [[ -z "$stray" ]] || refuse "the preparation left an untracked file"
    nest git commit -q -m "chore(release): $tag" || refuse "git cannot make the release commit"
    made="$(git rev-parse --verify HEAD)" || refuse "git cannot name the release commit"
    merge_why=""
    merge_bump "$made" || refuse "the release commit is not canonical: $merge_why"
    [[ "$(git rev-parse --verify "$made^")" == "$head" ]] || refuse "the release commit does not stand on $head"
    # The notes belong to this one commit and are complete before its branch exists. `ln` never replaces a file, and nothing
    # removes one: two preparations can make the same commit within one second, and then they share the notes.
    page="$top/dist/RELEASE_NOTES-$made.md"
    mkdir -p "$top/dist" || refuse "dist cannot be made"
    [[ -d "$top/dist" && ! -L "$top/dist" ]] || refuse "dist is not a plain directory for the notes"
    draft="$(mktemp "$top/dist/.notes.XXXXXX")" || refuse "the notes cannot be written"
    printf '%s\n\n%s\n' "$proof_line" "${notes:-Release $tag}" >"$draft" && chmod 0644 "$draft" || { rm -f "$draft"; refuse "the notes cannot be written"; }
    [[ -d "$page" ]] || ln "$draft" "$page" 2>/dev/null || true
    same=0
    [[ -f "$page" && ! -L "$page" ]] && cmp -s "$draft" "$page" || same=1
    rm -f "$draft"
    ((same == 0)) || refuse "$page exists with other content, or cannot be written"
    # Another writer may edit this checkout meanwhile, but a HEAD that moved is no longer the P the receipts speak of.
    [[ "$(git -C "$top" rev-parse --verify HEAD)" == "$head" ]] || refuse "HEAD of the checkout moved away from $head during the preparation"
    git update-ref "refs/heads/$candidate" "$made" 0000000000000000000000000000000000000000 ||
        refuse "another preparation made the branch $candidate, or is making it; the notes of $made stay in dist"
    echo "release-prepare: ok: $made is $tag on $head, branch $candidate; notes in dist/RELEASE_NOTES-$made.md; nothing was pushed"

# `release-verify bundles=<dir>`: HEAD is a canonical release commit, and the directory holds exactly the two tarballs of
# its version and the file `manifest`. The manifest names what was built: `commit=` and `tree=` of the release commit, then
# one sha256 line for each tarball in name order. It must equal HEAD, its tree and the bytes read here, so bundles of
# another commit refuse, also when that commit has the same version. Each is read once, as data, and never run or unpacked: one gzip member without a name or comment, then exactly
# four plain ustar members with neutral owners and no extended header, the inner SHA256SUMS, `install` of this commit, an
# `ae-core` of the named platform with the version string, and no home directory of a build account. The release-level SHA256SUMS names the hash of the bytes that were
# checked, and it replaces an old file by a rename.

# Check two prebuilt bundles against the release commit HEAD and write their SHA256SUMS (bundles=<absolute dir>)
release-verify *args:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    {{ RECEIPT }}
    {{ PROOF }}
    {{ MERGE_PROOF }}
    refuse() { echo "release-verify: refused: $*" >&2; exit 1; }
    [[ $# == 1 && "$1" == bundles=/* ]] || refuse "usage: just release-verify bundles=<absolute dir>"
    dir="${1#bundles=}"
    proof_identity || refuse "$proof_why"
    reply_dir="$(mktemp -d)" || refuse "no temporary directory can be made"
    trap 'status=$?; rm -rf "$reply_dir" || true; exit "$status"' EXIT
    merge_why=""
    head="$id_head"
    tree="$id_tree"
    merge_bump "$head" || refuse "HEAD is not a canonical release commit: $merge_why"
    version="$(git log -1 --format=%s "$head")" || refuse "git cannot read the release commit"
    version="${version#"chore(release): v"}"
    [[ -f "$dir/manifest" && ! -L "$dir/manifest" ]] && head -c 1025 "$dir/manifest" >"$reply_dir/manifest" || refuse "$dir/manifest cannot be read"
    printf 'commit=%s\ntree=%s\n' "$head" "$tree" >"$reply_dir/want"
    head -n 2 "$reply_dir/manifest" | cmp -s - "$reply_dir/want" || refuse "the bundles were not built from HEAD $head: the manifest names another commit or tree"
    want="ae-$version-darwin-arm64.tar.gz ae-$version-linux-x86_64-musl.tar.gz"
    have="$(cd "$dir" && shopt -s dotglob && printf '%s ' *.tar.gz)" || refuse "$dir cannot be read"
    [[ "${have% }" == "$want" ]] || refuse "$dir does not hold exactly the two bundles of $version"
    [[ ! -d "$dir/SHA256SUMS" ]] || refuse "$dir/SHA256SUMS is a directory"
    git cat-file blob "$head:install" >"$reply_dir/install" || refuse "git cannot read install of HEAD"
    cat >"$reply_dir/read.pl" <<'PERL'
    use strict;
    use warnings;
    use Compress::Raw::Zlib qw(crc32 Z_OK Z_BUF_ERROR Z_STREAM_END MAX_WBITS);
    use Digest::SHA qw(sha256_hex);
    my ($file, $root, $version, $install) = @ARGV;
    sub no_ { print STDERR "release-verify: refused: $root.tar.gz: $_[0]\n"; exit 1 }
    sub bytes { open(my $f, '<:raw', $_[0]) or no_("cannot read $_[0]"); local $/; my $d = <$f>; close($f) or no_("cannot read $_[0]"); return $d // '' }
    -f $file && !-l $file or no_('not a regular file');
    my $gz = bytes($file);
    length($gz) >= 18 && substr($gz, 0, 4) eq "\x1f\x8b\x08\0" or no_('not a plain gzip stream, or its header carries a name or a comment');
    my ($z) = Compress::Raw::Zlib::Inflate->new(-WindowBits => -MAX_WBITS, -Bufsize => 1 << 20, -LimitOutput => 1);
    $z or no_('the decompressor cannot start');
    my ($rest, $tar, $status) = (substr($gz, 10), '', Z_OK);
    while ($status != Z_STREAM_END) {
        my $before = length $rest;
        $status = $z->inflate($rest, my $part);
        $status == Z_OK || $status == Z_BUF_ERROR || $status == Z_STREAM_END or no_('the gzip stream is damaged');
        $tar .= $part;
        length($tar) <= 134217728 or no_('larger than 128 MiB when decompressed');
        $status == Z_STREAM_END || length($part) || length($rest) < $before or no_('the gzip stream is cut short');
    }
    length($rest) == 8 or no_('the gzip stream has no plain end, or bytes follow it');
    my ($crc, $size) = unpack('V2', $rest);
    $crc == crc32($tar) && $size == length $tar or no_('the gzip checksum or size is wrong');
    my %want = ("$root/" => '5 0555', "$root/ae-core" => '0 0555', "$root/install" => '0 0555', "$root/SHA256SUMS" => '0 0444');
    my ($at, %body) = (0);
    while (1) {
        my $h = substr($tar, $at, 512);
        length($h) == 512 or no_('the archive has no end marker');
        last if $h eq "\0" x 512;
        my ($name, $mode, $uid, $gid, $len, undef, $sum, $type, $link, $magic, undef, $user, $group, undef, undef, $prefix) =
            unpack('Z100 a8 a8 a8 a12 a12 a8 a1 Z100 a6 a2 Z32 Z32 a8 a8 Z155', $h);
        for ($mode, $uid, $gid, $len, $sum) { /\A *([0-7]+)[ \0]*\z/ or no_('a header holds a malformed number'); $_ = oct $1 }
        substr($h, 148, 8) = ' ' x 8;
        unpack('%32C*', $h) == $sum && $magic =~ /\Austar[ \0]\z/ or no_('a header is damaged or is not ustar');
        $type =~ /\A[05]\z/ && $prefix eq '' && $link eq '' or no_('a member is a link, a special file or an extended header');
        my $w = delete $want{$name} or no_('an unexpected or repeated member');
        sprintf('%s %04o', $type, $mode & 07777) eq $w or no_('a member has another kind or mode');
        "$uid $gid $user $group" eq '0 0 root root' or no_('a member names an owner');
        $type eq '0' || $len == 0 or no_('a directory has a size');
        $body{$name} = substr($tar, $at + 512, $len);
        length($body{$name}) == $len or no_('a member is cut short');
        $at += 512 + 512 * int(($len + 511) / 512);
    }
    substr($tar, $at) =~ /\A\0+\z/ && length($tar) % 512 == 0 or no_('bytes follow the end marker');
    %want and no_('a member is missing');
    my ($core, $script) = @body{"$root/ae-core", "$root/install"};
    my $mach = substr($core, 0, 8) eq "\xcf\xfa\xed\xfe\x0c\0\0\x01"; # 64-bit Mach-O, arm64
    my $elf = substr($core, 0, 6) eq "\x7fELF\x02\x01" && substr($core, 18, 2) eq "\x3e\0"; # 64-bit little-endian ELF, x86-64
    ($root =~ /-darwin-arm64\z/ ? $mach : $root =~ /-linux-x86_64-musl\z/ ? $elf : 0) or no_('ae-core is not an executable of the platform in the name');
    $body{"$root/SHA256SUMS"} eq sha256_hex($core) . "  ae-core\n" . sha256_hex($script) . "  install\n" or no_('the SHA256SUMS inside does not match the members');
    $script eq bytes($install) or no_('install is not the file of this commit');
    $core =~ /(?<![0-9])\Q$version\E(?![0-9])/ or no_("ae-core carries no $version string"); # 2026.12.1 is no part of 2026.12.10
    $tar !~ m{/(?:(?:Users|home)/[A-Za-z0-9_]|root/[A-Za-z0-9_.])} or no_('it carries a home directory of its build');
    print sha256_hex($gz), "  $root.tar.gz\n";
    PERL
    for archive in $want; do
        root="${archive%.tar.gz}"
        perl "$reply_dir/read.pl" "$dir/$archive" "$root" "$version" "$reply_dir/install" >>"$reply_dir/sums" || exit 1
    done
    cat "$reply_dir/want" "$reply_dir/sums" | cmp -s - "$reply_dir/manifest" || refuse "the manifest does not name exactly the two bundles and their hashes"
    proof_same "$head" "$tree" || refuse "$proof_why"
    page="$(mktemp "$dir/.sums.XXXXXX")" || refuse "SHA256SUMS cannot be written"
    cat "$reply_dir/sums" >"$page" && chmod 0644 "$page" && mv -f "$page" "$dir/SHA256SUMS" || { rm -f "$page"; refuse "SHA256SUMS cannot be written"; }
    echo "release-verify: ok: both bundles of $version were built from $head; nothing was published"

# ── Bundle ───────────────────────────────────────────────────────────

# Build one release bundle: ae-core + install + SHA256SUMS, tarred as
# ae-<version>-<platform>.tar.gz in the current directory.
#
# ONE SPELLING, and that is the whole point of the recipe. `just bundles` calls
# this once per platform rather than open-coding the same cp/chmod/tar twice,
# so a change to what a bundle IS cannot land on one platform and miss the
# other — and the shape is runnable on a laptop, where the suites pin it.
#
# The bundle's SHA256SUMS covers its two EXECUTABLE members by bare basename.
# It is a different file from the release-level SHA256SUMS, which covers the
# tarballs: this one is copied verbatim into ~/.ae/versions/<v>/ at install time
# and is what the installed core validates itself against.
bundle version platform binary:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    version="{{ version }}"
    platform="{{ platform }}"
    binary="{{ binary }}"
    [ -x "$binary" ] || { echo "Error: $binary is not an executable core" >&2; exit 1; }
    # THE MEMBER MUST BE THE VERSION THE BUNDLE CLAIMS, and the strong proof is
    # to ask it. That only works when this kernel can exec it: `just bundles`
    # cross-builds the Linux half on an Apple Silicon laptop, where the musl ELF
    # will not run. So the proof is asked of a NATIVE member, and degraded — out
    # loud, never silently — to a byte search for the version string in a
    # foreign one. Running the cross-built core is `just rust-linux-smoke`'s job
    # (it executes the x86_64 musl bundle in an amd64 container); this recipe
    # never pretends to have done that here.
    case "$(uname -s):$(uname -m)" in
        Darwin:arm64) host_platform=darwin-arm64 ;;
        Linux:x86_64) host_platform=linux-x86_64-musl ;;
        *) host_platform= ;;
    esac
    want="ae $version"
    if [ "$platform" = "$host_platform" ]; then
        # The FIRST line only: `--version` answers in two, the second naming the
        # tmux this machine has, which is not part of the version claim. Cut in
        # the shell, not through `head`: under `pipefail` a reader that stops
        # after one line hands the core a broken pipe on the second.
        got="$("$binary" --version)"
        got="${got%%$'\n'*}"
        [ "$got" = "$want" ] || { echo "Error: --version printed '$got', want '$want'" >&2; exit 1; }
    else
        # -F IS LOAD-BEARING. Without it the dots in a CalVer version are BRE
        # wildcards, so `2026.9.1` matches the bytes `2026x9y1` and a wrong or
        # corrupted foreign core passes the only proof this host can make.
        env LC_ALL=C grep -Fqa -- "$version" "$binary" ||
            { echo "Error: $binary carries no '$version' string — it is not a $version core" >&2; exit 1; }
        echo "==> $platform is foreign to this host: version proven by byte search, not by running it"
    fi
    root="ae-$version-$platform"
    # C83: a bundle root is published 0555, so `rm -rf` on a previous run's
    # directory fails "Permission denied" — a 0555 directory refuses the unlink
    # of its own entries. Make it writable first, the same way the installer
    # does for its own private trees.
    [ ! -e "$root" ] || chmod -R u+w "$root" 2>/dev/null || true
    rm -rf "$root"
    mkdir "$root"
    cp "$binary" "$root/ae-core"
    cp install "$root/install"
    if command -v sha256sum >/dev/null 2>&1; then
        sums() { sha256sum "$@"; }
    else
        sums() { shasum -a 256 "$@"; }
    fi
    # Bare basenames: the manifest is read relative to the directory holding it,
    # in the version directory as well as here, so it must not carry a path.
    ( cd "$root" && sums ae-core install > SHA256SUMS )
    chmod 0555 "$root/ae-core" "$root/install"
    chmod 0444 "$root/SHA256SUMS"
    chmod 0555 "$root"
    # Keep macOS xattrs out of bundles; GNU tar otherwise warns on WSL extraction.
    # The owner fields are neutral: a public archive does not name the account that packed it.
    tar_flags=(--no-xattrs)
    if tar --version 2>/dev/null | grep -qi bsdtar; then
        tar_flags+=(--no-mac-metadata --uid 0 --gid 0 --uname root --gname root)
    else
        tar_flags+=(--owner=root:0 --group=root:0)
    fi
    nest env COPYFILE_DISABLE=1 tar "${tar_flags[@]}" -czf "$root.tar.gz" "$root"
    echo "==> $root.tar.gz"

# Both release halves, and the release-level SHA256SUMS over them, built HERE.
#
# THIS IS THE RECIPE THAT BUILDS THE RELEASE, on this machine. It emits exactly the
# two platform tarballs and one SHA256SUMS manifest that `just release` publishes,
# so a release waits on no hosted run and `install` verifies the bytes it always did.
#
# It does NOT restate what a bundle is. `just bundle` remains the one
# definition, called once per platform, so a change to a bundle's shape still
# cannot land on one platform and miss the other.
#
# Apple Silicon only, and refused elsewhere rather than half-served: the
# darwin-arm64 half is the native build and the linux-x86_64-musl half is
# cross-linked against the Homebrew musl toolchain, and a Linux host has no way
# to produce the macOS half at all.
#
# Output lands in `dist/` (gitignored), wiped first — a stale tarball from a
# previous version must never reach a release.

# BUILD PATHS STAY OUT OF THE PUBLISHED BYTES. rustc writes the absolute path of each dependency source into
# panic locations, and a C compiler does the same for `__FILE__`, so a release binary would name the home
# directory of whoever built it. The compilers map the cargo home, the rustup home and the checkout to fixed
# names at build time; nothing edits a finished binary. A value of RUSTFLAGS or CFLAGS that is already set is
# kept in front. RUSTFLAGS in the environment replaces `build.rustflags` of a cargo config, and this
# repository sets none. A directory that does not exist, or whose name holds a blank, is skipped or refused.
# CARGO_ENCODED_RUSTFLAGS makes cargo ignore RUSTFLAGS, also when it is empty, so a set one refuses: the map would be lost.
BUILD_PATHS := '''
    if [[ -n "${CARGO_ENCODED_RUSTFLAGS+set}" ]]; then
        echo "Error: CARGO_ENCODED_RUSTFLAGS is set and would drop the build path map: unset it and use RUSTFLAGS" >&2
        exit 1
    fi
    map_build_path() {
        local dir="$1" name="$2" real
        real="$(cd -P -- "$dir" 2>/dev/null && pwd -P)" || return 0
        case "$dir$real" in *[[:space:]]*) echo "Error: the build path $dir holds a blank and cannot be mapped" >&2; return 1 ;; esac
        export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$real=$name"
        export CFLAGS="${CFLAGS:+$CFLAGS }-ffile-prefix-map=$real=$name"
        if [[ "$dir" != "$real" ]]; then
            export RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$dir=$name"
            export CFLAGS="$CFLAGS -ffile-prefix-map=$dir=$name"
        fi
    }
    map_build_path "${CARGO_HOME:-$HOME/.cargo}" /cargo
    map_build_path "${RUSTUP_HOME:-$HOME/.rustup}" /rustup
    map_build_path "$PWD" /ae
'''

# Build both platform bundles + the release SHA256SUMS into ./dist
bundles: _build-host
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    {{ DETACHED }}

    case "$(uname -s):$(uname -m)" in
        Darwin:arm64) : ;;
        *)
            echo "Error: just bundles needs an Apple Silicon host — it builds darwin-arm64 natively and cross-links linux-x86_64-musl" >&2
            exit 1
            ;;
    esac

    command -v {{ RUST_MUSL_CC }} >/dev/null 2>&1 || {
        echo "Error: {{ RUST_MUSL_CC }} not found — the linux-x86_64-musl half cannot be linked." >&2
        echo "       brew install messense/macos-cross-toolchains/x86_64-unknown-linux-musl" >&2
        exit 1
    }

    # llvm-readobj comes from the PINNED toolchain's llvm-tools component
    # (rust-toolchain.toml), never from whatever binutils a laptop happens to
    # carry: macOS ships no readelf, and a static proof that depends on the
    # machine is a proof that silently stops running.
    readobj="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-readobj"
    [ -x "$readobj" ] || { echo "Error: $readobj is missing — rustup component add llvm-tools" >&2; exit 1; }

    nest_capture version just version
    out="dist"
    native_bin="target/{{ RUST_NATIVE_TARGET }}/release/ae"
    musl_bin="target/{{ RUST_CROSS_TARGET }}/release/ae"

    # BOTH HALVES IN ONE CARGO INVOCATION: two `--target` flags give one
    # jobserver and one build-directory lock, so the two single-codegen-unit
    # `ae` compiles (lto = thin, codegen-units = 1, both unchanged) run side by
    # side instead of one after the other (two sequential builds took 343 s in a
    # release). Two cargo PROCESSES on one target dir would queue on the lock
    # instead, so this stays one process. An explicit `--target` puts the native
    # binary under target/<triple>/release/, which is why `native_bin` names the
    # triple; `just install` and `just rust-build-release` build the host alone
    # and keep target/release/ae.
    #
    # ring's build script compiles C for the target, so the cross build needs a
    # musl C COMPILER as well as a musl linker. The linker is pinned in
    # .cargo/config.toml; CC_<target> is what the `cc` crate reads, it is scoped
    # to the musl target so it leaves the native half alone, and it is set HERE
    # rather than there because that name does not exist on a Linux host, where
    # Ubuntu's musl-tools ships plain `musl-gcc`. The build runs `detached` (#345), so a
    # TERM to the release ends both compiles before the recipe exits; bash exports an assignment
    # that precedes a function call to the commands the function runs, so cargo still sees it.
    {{ BUILD_PATHS }}
    CC_x86_64_unknown_linux_musl={{ RUST_MUSL_CC }} \
        detached cargo build --release --locked --target {{ RUST_NATIVE_TARGET }} --target {{ RUST_CROSS_TARGET }}

    # The native half is RUN, which is the whole reason it is the native half.
    echo "==> native: $("$native_bin" --version)"

    # The musl half is proven STATIC. It cannot be run here — `just rust-linux-smoke`
    # runs its `--version` in an amd64 container, and no recipe proves the musl
    # DNS/NSS lookup. What a laptop can prove is the link, and the authoritative
    # signal is the absence of a PT_INTERP segment: no program interpreter means
    # no dynamic loader.
    #
    # Capture FIRST. Piping llvm-readobj straight into grep would turn a broken
    # readobj into "no PT_INTERP found", which is to say into a pass.
    headers="$("$readobj" --program-headers "$musl_bin")"
    if printf '%s\n' "$headers" | grep -q 'PT_INTERP'; then
        echo "Error: the musl binary has a PT_INTERP segment — it is dynamically linked" >&2
        printf '%s\n' "$headers" >&2
        exit 1
    fi
    # Second, independent signal. Rust musl builds are static-pie, which `file`
    # spells "static-pie linked" or "statically linked" depending on version —
    # both contain "static"; a dynamic build says "dynamically".
    described="$(file -b "$musl_bin")"
    case "$described" in
        *dynamically*) echo "Error: file reports a dynamic binary: $described" >&2; exit 1 ;;
        *static*) : ;;
        *) echo "Error: file does not report a static binary: $described" >&2; exit 1 ;;
    esac
    echo "==> musl: static proof ok — $described"

    # C83 again: a bundle root is published 0555, and a 0555 directory refuses
    # the unlink of its own entries, so a previous run's tree is made writable
    # before it is removed.
    [ ! -e "$out" ] || chmod -R u+w "$out" 2>/dev/null || true
    rm -rf "$out"
    mkdir "$out"

    nest just bundle "$version" darwin-arm64 "$native_bin"
    nest just bundle "$version" linux-x86_64-musl "$musl_bin"
    for platform in darwin-arm64 linux-x86_64-musl; do
        root="ae-$version-$platform"
        mv "$root.tar.gz" "$out/"
        chmod -R u+w "$root" 2>/dev/null || true
        rm -rf "$root"
    done

    # THE RELEASE-LEVEL MANIFEST, and a different file from the SHA256SUMS
    # inside each bundle: this one covers the two TARBALLS. `install` reads it
    # to discover the latest version and to verify an archive before extracting
    # it, so its bytes are a contract — `<sha256><SP><SP><basename>`, bare
    # basenames, glob order — byte-identical to the `sha256sum -- ae-*.tar.gz`
    # the publish job ran.
    if command -v sha256sum >/dev/null 2>&1; then
        sums() { sha256sum "$@"; }
    else
        sums() { shasum -a 256 "$@"; }
    fi
    ( cd "$out" && sums -- ae-*.tar.gz > SHA256SUMS )

    echo "==> $out/"
    ls -l "$out"

# ── Install ──────────────────────────────────────────────────────────

# Checkout-mode installation through the same door a release install uses.
#
# NOT `./install`: since slice Z4 that script is a fetch-only bootstrap and
# would download a release over the developer's own build. Bundling the local
# binary first keeps `bundle` the ONE spelling of what a bundle is, and the
# checkout then publishes through `_install` exactly as a downloaded one does.
#
# NO `_build-host`: whoever builds ae from source installs it on any machine, a MacBook included,
# even one that opted in to refuse every other build ("Build hosts").
install:
    #!/usr/bin/env bash
    set -euo pipefail
    version="$(just version)"
    case "$(uname -s):$(uname -m)" in
        Darwin:arm64) platform=darwin-arm64 ;;
        Linux:x86_64) platform=linux-x86_64-musl ;;
        *) echo 'Error: unsupported platform' >&2; exit 1 ;;
    esac
    cargo build --release --locked
    just bundle "$version" "$platform" target/release/ae
    ./target/release/ae _install --from "ae-$version-$platform"

# ── Docs ─────────────────────────────────────────────────────────────
# Optional. Requires `pip install mkdocs-material`.

# Serve the docs site locally with live reload
docs:
    mkdocs serve

# Build the static docs site into ./site (gitignored)
docs-build:
    mkdocs build --strict

# ── Quick Reference ──────────────────────────────────────────────────

# Show available recipes
help:
    @just --list

# ── Rust core lanes (epic #79 / #80) ─────────────────────────────────
# Bash recipes above remain for policy-frozen glue. Everything below is prefixed
# `rust-` and owns core/toolchain work.
#
# PINS ARE THE CONTRACT. This block is the single source of truth for dev-tool
# versions. `rust-setup` installs shared product-development tools; the human-run
# fuzz lane checks its optional cargo-fuzz pin itself. The product compiler pin lives
# in rust-toolchain.toml (cargo/rustup read it, just does not).
#
# EVERY graph-consuming cargo invocation below passes `--locked`. Without it
# cargo will happily UPDATE Cargo.lock to satisfy a build and then report green —
# a committed lockfile that no lane ever enforces is decoration. `cargo fmt` is
# the one exception: it does not resolve the dependency graph.
# Two spellings differ and are not interchangeable:
#   cargo-deny takes it as a GLOBAL option  -> `cargo deny --locked check`
#     (`cargo deny check --locked` exits 2 — measured)
#   cargo-mutants does not accept it at all -> `--cargo-arg=--locked` passes it
#     through to the cargo it drives (measured; bare `--locked` is rejected)

# `just` is a PREREQUISITE of the bootstrap contract, not something rust-setup
# installs — you cannot run a recipe that installs the tool running the recipe.
# The pin is recorded HERE anyway so the checkout has ONE source of truth to read
# for the `just` version a release demands.
JUST_VERSION := "1.57.0"

NEXTEST_VERSION := "0.9.151"
TAPLO_VERSION := "0.10.0"
DENY_VERSION := "0.20.2"
MUTANTS_VERSION := "27.1.0"
LLVM_COV_VERSION := "0.9.0"
# The fuzz lane's three pins. cargo-fuzz is installed on request, not by
# `rust-setup`, because the lane is human-run. FUZZ_TOOLCHAIN is the lane's ONE
# nightly source — there is no fuzz/rust-toolchain.toml. Fuzz execution passes
# `cargo +{{ FUZZ_TOOLCHAIN }}`; compile checks use the product's unchanged pin.
CARGO_FUZZ_VERSION := "0.13.2"
FUZZ_TOOLCHAIN := "nightly-2026-08-20"
FUZZ_TARGETS := "archive_harness console_draft_name config_parse meta_parse launch_cmd_lex config_command config_roster_edit quota_claude_cache quota_feed quota_codex_rollout quota_grok_log quota_agy_output quota_go_usage quota_copilot_user quota_muse_usage agy_limit_pane quota_history usage_claude_transcript usage_codex_rollout usage_prices usage_scan_journal harness_observed picker_agents launch_stamp last_live_epochs codex_config sanitize_field request_id_select events_parse worker_birth event_stamp journal_append board_claude board_codex board_grok board_muse board_agy board_opencode brief_retry_record self_reseat_request challenge_summary console_command app_view app_instance ask_unframe lease_holder card_body effort_flag effort_record effort_fold taskrec_fold token_parse codex_developer_record link_scan reader_decode reader_markdown panel_episode startup_dialog unreach_fold login_fold jump_return wait_moved autoreseat_episode dialog_episode stats_fold stats_store stats_disk tool_calls_claude tool_calls_codex usage_lines tool_stats_fold tool_stats_incr tool_stats_doc memo_view worktree_porcelain opencode_variant redact_text desk_record desk_backlog desk_pin watchdog_checkpoint web_request topic_card vendorblock_record tool_version web_decide_choices web_sessions control_stream evidence_models_dev evidence_store chat_md telegram_blocked orchestrator_wake cluster_proof teams_target teams_envelope teams_cursor teams_binding teams_sticky teams_seen teams_sent_ids teams_held teams_nonce teams_intent teams_ledger teams_halt teams_scan teams_owner teams_source policy_files refresh_store claude_witness fleet_state hookstate_record instance_card instance_card_state"
# Arrived with the FIRST runtime dependency (P4.3): cargo-deny gates the graph's
# advisories/licenses/bans/sources, cargo-vet gates its PROVENANCE (who reviewed
# the code). See `rust-vet`.
VET_VERSION := "0.10.2"
# The changelog generator. An UNPINNED generator means CHANGELOG.md and the GitHub
# release body differ by machine and drift under us, so it is installed and probed
# like every other dev tool.
GIT_CLIFF_VERSION := "2.13.1"

# The local Linux gates (`just rust-linux`, `just rust-linux-26`) fetch two
# binaries onto the host and run everything else inside a container. Each base
# image is pinned by its MANIFEST DIGEST — --platform selects the arm64/amd64
# variant out of the same list — and both fetched binaries are digest-checked on
# the way in. rustup-init comes from the VERSIONED archive URL, never the moving
# dist one, so the digests below keep holding.
LINUX_IMAGE := "ubuntu:24.04@sha256:008173c23f95b170204355c12626cb5a965d779a7e1283b09e9cffbb1bf33ca3"
# Ubuntu 26.04 is the second validated Linux host: it ships tmux 3.6, which asks
# the session bus for a systemd transient scope whenever it spawns or respawns a
# pane child, and uutils coreutils in place of GNU's. Only `just rust-linux-26` uses it.
LINUX_IMAGE_26 := "ubuntu:26.04@sha256:6a06111c3b0a8600feadb270aec771dc239bf407b25625f93f44ab00e11f4d3c"
RUSTUP_VERSION := "1.29.1"
LINUX_JUST_SHA_ARM64 := "f225044a81adea6e0b3a8b9370aaf374e6af76c8735ae263ac993df55fd137ec"
LINUX_RUSTUP_SHA_ARM64 := "15f6e4ce9f583b929c996c91562bad6d4454f3281de858b02cdfdef615fac433"

# The foreign target. musl, not gnu — ae ships a STATIC binary with no host
# runtime dependency, and gnu is not that (see rust-toolchain.toml for the NSS caveat).
# It is LINKED here now, by `just bundles`, which builds the Linux release half
# on this laptop; it is RUN by `just rust-linux-smoke`, which executes the bundled
# musl core's `--version` in an amd64 container.

RUST_CROSS_TARGET := "x86_64-unknown-linux-musl"

# The native release half's triple. `just bundles` names it with `--target`, in
# the one cargo invocation that also builds the foreign half, so the native
# binary lands in target/<this>/release/ae. It is the host half of
# rust-toolchain.toml's two targets; `tests/it/gate.rs` refuses drift between them.

RUST_NATIVE_TARGET := "aarch64-apple-darwin"

# The musl C compiler and linker driver, in the spelling the prebuilt Homebrew
# tap publishes (messense/macos-cross-toolchains). ONE name, three readers: the
# linker pin in `.cargo/config.toml`, the `CC_x86_64_unknown_linux_musl` the
# `cc` crate reads when ring compiles C for the target, and the advisory in
# `rust-setup`. `tests/it/gate.rs` refuses drift between this and the config.
#
# It is deliberately NOT installed by `rust-setup`: a cross toolchain is a
# machine dependency of RELEASING, and the bootstrap contract (rustup + just,
# nothing else) covers developing. Ubuntu names the same tool `musl-gcc`, which
# is why a Linux host overrides the linker (`.cargo/config.toml`) rather than
# sharing this pin.

RUST_MUSL_CC := "x86_64-unknown-linux-musl-gcc"

# Bootstrap: rustup toolchain + the pinned dev tools. Idempotent — every tool is
# version-checked first, so a second run installs nothing. Honest prerequisites:
# rustup and just, nothing else.

# Install the pinned Rust toolchain + dev tools (idempotent)
rust-setup:
    #!/usr/bin/env bash
    set -euo pipefail

    command -v rustup >/dev/null || { echo "error: rustup is required (https://rustup.rs)" >&2; exit 1; }

    # No toolchain argument: rustup resolves the ACTIVE toolchain, which in this
    # directory is rust-toolchain.toml — channel, profile, components and both
    # targets come from the pin rather than being restated here.
    echo "==> toolchain (rust-toolchain.toml)"
    rustup toolchain install --no-self-update

    # `cargo install` compiles from source and is slow, so it runs only on an
    # actual version mismatch. Each probe prints the tool's own reported version
    # and matches the pin as a WHOLE WORD — a prefix match would accept 0.9.1430.
    ensure() {
        local crate="$1" want="$2" probe="$3"
        local have
        have="$(eval "$probe" 2>/dev/null | tr -c '0-9A-Za-z.' '\n' | grep -Fx "$want" || true)"
        if [ -n "$have" ]; then
            printf '    ok   %-16s %s\n' "$crate" "$want"
            return 0
        fi
        printf '    ==>  %-16s installing %s\n' "$crate" "$want"
        cargo install --locked --version "$want" "$crate"
    }

    echo "==> pinned dev tools"
    ensure cargo-nextest  "{{ NEXTEST_VERSION }}"  'cargo nextest --version'
    ensure taplo-cli      "{{ TAPLO_VERSION }}"    'taplo --version'
    ensure cargo-deny     "{{ DENY_VERSION }}"     'cargo deny --version'
    ensure cargo-mutants  "{{ MUTANTS_VERSION }}"  'cargo mutants --version'
    ensure cargo-llvm-cov "{{ LLVM_COV_VERSION }}" 'cargo llvm-cov --version'
    ensure cargo-vet      "{{ VET_VERSION }}"      'cargo vet --version'
    ensure git-cliff      "{{ GIT_CLIFF_VERSION }}" 'git-cliff --version'

    # REPORTED, NOT PROVISIONED, and never fatal. The musl cross toolchain is
    # needed by `just bundles` (and so by `just release`) and by nothing else:
    # `just rust-check` and `just rust-build-release` are native lanes. A clone
    # that only develops is complete without it, so this prints the one line
    # that fixes it and moves on. Both spellings are accepted because the tap
    # publishes the triple-prefixed name and the keg carries the short one.
    echo "==> musl cross toolchain (optional — only 'just bundles' links it)"
    if command -v {{ RUST_MUSL_CC }} >/dev/null 2>&1 || command -v x86_64-linux-musl-gcc >/dev/null 2>&1; then
        printf '    ok   %-16s %s\n' "musl cc" "{{ RUST_MUSL_CC }}"
    else
        printf '    --   %-16s absent; just bundles cannot link the Linux half\n' "musl cc"
        printf '         brew install messense/macos-cross-toolchains/x86_64-unknown-linux-musl\n'
    fi

    echo "==> ready — run: just rust-check"

# THE RUN'S START SNAPSHOT: `HEAD`, the tree hash and `clean` or `dirty`, as one line,
# or empty when git cannot say. `just` evaluates every top-level assignment before it
# runs any recipe, so this is read before the first dependency of `rust-check` starts,
# which is the only point that is "the start of the whole run" without adding a
# dependency to the gate. The receipt writer compares it with the end of the run.
# It never fails `just` (a non-git directory gives an empty snapshot) and takes no git
# lock. Untracked files count whatever the git config says, and a status that git cannot
# read is `dirty`. It needs only `sh` and `git` on `PATH`, and it costs one `git status` per `just`
# invocation.
RUN_START := `h="$(git rev-parse --verify -q HEAD 2>/dev/null)"; t="$(git rev-parse --verify -q 'HEAD^{tree}' 2>/dev/null)"; [ -n "$h" ] && [ -n "$t" ] || exit 0; if s="$(git --no-optional-locks status --porcelain --untracked-files=all 2>/dev/null)" && [ -z "$s" ]; then echo "$h $t clean"; else echo "$h $t dirty"; fi`

# Its last act is the GATE RECEIPT (`RECEIPT` below): a whole green run on a clean
# committed tree writes one file naming that tree, so `just release` need not run
# nextest again. The writer is HERE, after the four dependencies, and nowhere else:
# `rust-test`, the lane, `pre` and every filtered run never reach it, so a partial
# or advisory run cannot leave a receipt. A failed dependency stops `just` before
# this body, so a red run neither writes one nor touches the last one. A receipt
# vouches only for the tree the whole run tested: it is written only when the run
# STARTED on a clean tree and the tree is still clean with the same HEAD and tree
# hash at the END (`RUN_START` above); a commit, a reset or a cleanup while the tests
# ran writes none. The receipt is a report and never a failure: whatever goes wrong
# here is one `gate-receipt:` line on stderr and the gate keeps its green exit status.

# The gate: everything a change must pass before it is offered for review
rust-check: _build-host rust-fmt-check rust-lint rust-fuzz-check rust-test
    #!/usr/bin/env bash
    set -euo pipefail
    # The receipt's `cargo nextest` calls go without a compiler wrapper, as every other
    # cargo call of the gate does (the note on SIZING below).
    export RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER=
    {{ RECEIPT }}
    {{ RECEIPT_INVENTORY }}
    # A receipt vouches only for the tree the whole run tested. `just` recorded
    # HEAD, the tree hash and the cleanliness when it STARTED (RUN_START); the tree
    # must still be clean, on that HEAD and that tree hash, when the run ENDS.
    receipt_start="{{ RUN_START }}"
    receipt_steady() {
        local head_now tree_now
        if [[ -n "$(git status --porcelain --untracked-files=all 2>/dev/null || echo unreadable)" ]]; then
            receipt_why="the working tree is not clean, and a receipt names a committed tree"
            return 1
        fi
        head_now="$(git rev-parse --verify -q HEAD 2>/dev/null || true)"
        tree_now="$(git rev-parse --verify -q 'HEAD^{tree}' 2>/dev/null || true)"
        if [[ "$head_now" != "$receipt_head" || "$tree_now" != "$receipt_tree" ]]; then
            receipt_why="HEAD or the tree moved during the run (started on ${receipt_head:0:12}, ended on ${head_now:0:12}), so the tests did not run on the tree the receipt would name"
            return 1
        fi
    }
    receipt_write() {
        local common root dir tree tmp receipt_head receipt_tree receipt_state
        read -r receipt_head receipt_tree receipt_state <<<"$receipt_start" || true
        if [[ -z "$receipt_head" || -z "$receipt_tree" || -z "$receipt_state" ]]; then
            receipt_note "not written: git did not name the tree when the run started"
            return 0
        fi
        if [[ "$receipt_state" != clean ]]; then
            receipt_note "not written: the working tree was not clean when the run started, and a receipt names a committed tree"
            return 0
        fi
        common="$(git rev-parse --git-common-dir 2>/dev/null || true)"
        root="$(receipt_root "$common")" || { receipt_note "not written: not inside a git checkout"; return 0; }
        # A receipt names a COMMITTED tree. Staged, unstaged and untracked changes all
        # mean the tests ran on something no tree hash names.
        receipt_steady || { receipt_note "not written: $receipt_why"; return 0; }
        # Tests that the lane repeated are named in the receipt, which then is version 2.
        receipt_repeats "{{ REPEAT_RECORD }}" whole "$receipt_head" "$receipt_tree" || { receipt_note "not written: $receipt_why"; return 0; }
        dir="$root/.local/gate-receipts"
        if [[ -L "$dir" ]] || ! mkdir -p "$dir" 2>/dev/null; then
            receipt_note "not written: $dir is not a usable directory"
            return 0
        fi
        tree="$receipt_tree"
        tmp="$(mktemp "$dir/.tmp.XXXXXX" 2>/dev/null)" || { receipt_note "not written: $dir is not writable"; return 0; }
        # Built from the same readers the release uses, and read back by the strict
        # reader before it is published, so a receipt that is written is one that parses.
        # The steady check runs again right before the publish, after the slow probes.
        if receipt_body >"$tmp" && receipt_parse "$tmp" && receipt_steady && mv "$tmp" "$dir/$tree"; then
            receipt_note "wrote $dir/$tree"
        else
            rm -f "$tmp"
            receipt_note "not written: ${receipt_why:-the receipt could not be published}"
        fi
    }
    receipt_repeats_up "{{ REPEAT_RECORD }}" "{{ REPEAT_CALLER }}"
    receipt_write || true
    exit 0

# Cargo fmt runs `detached`, as every cargo step of the gate does (#342): `exec` alone left its
# rustfmt children running after a TERM. taplo is the last command and is exec'd, so the TERM
# that just passes on reaches taplo itself.
# Check formatting in both languages of the build: Rust and TOML
rust-fmt-check:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    {{ DETACHED }}
    detached cargo fmt --all --check
    detached cargo fmt --manifest-path fuzz/Cargo.toml --check
    exec taplo fmt --check

# Auto-format Rust + TOML
rust-fmt:
    cargo fmt --all
    cargo fmt --manifest-path fuzz/Cargo.toml
    taplo fmt

# `-D warnings` is what makes [lints] a gate rather than a suggestion — which is
# also why unwrap_used/expect_used are declared "warn" in Cargo.toml and still
# fail here. --all-targets so tests are linted too.

# THE ONE SIZING HELPER of every heavy recipe: the test lane (_tmux-isolated),
# rust-lint and rust-fuzz-check include it with `{{ SIZING }}` and call
# `size_counts`, so the arithmetic below exists once and tests/it/gate.rs pins
# that no recipe carries a copy. It is shell text interpolated into those
# recipes (not a script file), so every caller shares one shell with it.
#
# Each count is the LEAST of its ceilings, so a shell profile that exports a wide
# NEXTEST_TEST_THREADS or CARGO_BUILD_JOBS can lower a run but never lift it past
# what jobs-budget says is free right now. Threads: jobs-budget (the online CPU
# count without it), the lane ceiling `lane_threads` (the first of the three named
# values at the top of the helper), an inherited NEXTEST_TEST_THREADS. The test
# lane then reads load1 ONCE, at its start (size_load): above `load_ceiling`, or
# unreadable, the threads fall to `loaded_threads` and the lane says so on stderr.
# That guard only lowers and never refuses, waits or aborts: an unattended gate
# has to start. A lane override (AE_TEST_THREADS) is not guarded; it replaces the
# rule.
# Jobs: jobs-budget, an inherited CARGO_BUILD_JOBS. Only one positive integer of at
# most three digits is a ceiling (jobs-budget's answer too: a longer one wraps the
# arithmetic, and it is ignored): a relative count such as -2, num-cpus, default or
# an oversize value is NO ceiling, is said to be ignored and never enters the
# arithmetic. Never blocks on jobs-budget. The one deliberate per-run override is
# the lane's own AE_TEST_THREADS / AE_TEST_JOBS (same shape), which replace the
# rule; a malformed one exits 2 rather than guess. The result is exported, so it
# also beats a [build] jobs in a user's cargo config. Without jobs-budget there is
# no live ceiling for the jobs: an inherited value stands untouched (cargo reads a
# relative one itself), else cargo's own default.
#
# size_counts sets threads, jobs, threads_from, jobs_from and exports
# NEXTEST_TEST_THREADS (always) and CARGO_BUILD_JOBS (unless it stands untouched);
# size_say <label> prints the ceilings that applied on stderr; size_load <label>
# applies the load guard to the threads size_counts chose (the test lane calls it);
# load1_now and load_above are the one reading of the machine's load, shared with
# the stress lane's start refusal.
#
# Including the helper also empties RUSTC_WRAPPER and CARGO_BUILD_RUSTC_WRAPPER, so
# no cargo call of those recipes (nor of the release doctest step) runs through a
# compiler wrapper from the caller's shell or `~/.cargo/config.toml`: the repo does not
# use sccache (`.cargo/config.toml`). An empty value, not an unset one, because cargo
# (measured, 1.97.1) reads an empty RUSTC_WRAPPER as "no wrapper" even over a
# `build.rustc-wrapper` config value, which `unset` leaves in force. A cargo call that
# probes or compiles with rustc (not `cargo fmt`) runs `$RUSTC_WRAPPER rustc -vV`, so
# even a call with nothing to compile starts the one per-user sccache server, and that
# server keeps the TMPDIR of the call that started it: a lane scratch the lane then
# deletes (docs/troubleshooting.md). tests/it/gate.rs pins it with a fake wrapper.
SIZING := '''
    export RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER=
    lane_threads=16
    loaded_threads=8
    load_ceiling=14
    plain() { [[ "$1" =~ ^[1-9][0-9]{0,2}$ ]]; }
    load1_now() {
        local load
        load="$(env LC_ALL=C uptime 2>/dev/null | sed -n 's/.*load averages*: *\([0-9.]*\).*/\1/p' | head -n 1 || true)"
        if [[ "$load" =~ ^[0-9]+(\.[0-9]+)?$ ]]; then printf '%s' "$load"; fi
    }
    load_above() { env LC_ALL=C awk -v load="$1" -v ceiling="$load_ceiling" 'BEGIN { exit !(load + 0 > ceiling + 0) }'; }
    size_counts() {
        local ceiling budget=""
        if [[ -n "${AE_TEST_THREADS:-}" ]] && ! plain "$AE_TEST_THREADS"; then
            echo "Error: AE_TEST_THREADS must be one positive integer of at most three digits, got: $AE_TEST_THREADS" >&2
            exit 2
        fi
        if [[ -n "${AE_TEST_JOBS:-}" ]] && ! plain "$AE_TEST_JOBS"; then
            echo "Error: AE_TEST_JOBS must be one positive integer of at most three digits, got: $AE_TEST_JOBS" >&2
            exit 2
        fi
        if [[ -z "${AE_TEST_THREADS:-}" || -z "${AE_TEST_JOBS:-}" ]] && command -v jobs-budget >/dev/null 2>&1; then
            budget="$(jobs-budget 2>/dev/null || true)"
            plain "$budget" || budget=""
        fi
        if [[ -n "${AE_TEST_THREADS:-}" ]]; then
            threads="$AE_TEST_THREADS"
            threads_from=override
        else
            threads_from=budget
            ceiling="$budget"
            if [[ -z "$budget" ]]; then
                threads_from=cpus
                ceiling="$(getconf _NPROCESSORS_ONLN 2>/dev/null || true)"
                [[ "$ceiling" =~ ^[0-9]+$ ]] || ceiling=8
            fi
            threads=$((ceiling < lane_threads ? ceiling : lane_threads))
            if [[ -n "${NEXTEST_TEST_THREADS:-}" ]]; then
                if ! plain "$NEXTEST_TEST_THREADS"; then
                    threads_from="$threads_from; env $NEXTEST_TEST_THREADS ignored"
                elif ((NEXTEST_TEST_THREADS < threads)); then
                    threads_from="env; $threads_from $ceiling"
                    threads="$NEXTEST_TEST_THREADS"
                else
                    threads_from="$threads_from; env $NEXTEST_TEST_THREADS"
                fi
            fi
        fi
        export NEXTEST_TEST_THREADS="$threads"
        if [[ -n "${AE_TEST_JOBS:-}" ]]; then
            jobs_from=override
            jobs="$AE_TEST_JOBS"
            export CARGO_BUILD_JOBS="$jobs"
        elif [[ -n "$budget" ]]; then
            jobs_from=budget
            jobs="$budget"
            if [[ -n "${CARGO_BUILD_JOBS:-}" ]]; then
                if ! plain "$CARGO_BUILD_JOBS"; then
                    jobs_from="budget; env $CARGO_BUILD_JOBS ignored"
                elif ((CARGO_BUILD_JOBS < budget)); then
                    jobs_from="env; budget $budget"
                    jobs="$CARGO_BUILD_JOBS"
                else
                    jobs_from="budget; env $CARGO_BUILD_JOBS"
                fi
            fi
            export CARGO_BUILD_JOBS="$jobs"
        else
            jobs_from="cargo default"
            [[ -z "${CARGO_BUILD_JOBS:-}" ]] || jobs_from=env
        fi
    }
    size_say() {
        echo "$1: nextest threads $NEXTEST_TEST_THREADS ($threads_from), cargo jobs ${CARGO_BUILD_JOBS:-unset} ($jobs_from)" >&2
    }
    size_load() {
        local load1 why
        [[ "$threads_from" != override ]] || return 0
        load1="$(load1_now)"
        if [[ -z "$load1" ]]; then
            why="load1 cannot be read"
        elif load_above "$load1"; then
            why="load1 $load1 is above $load_ceiling"
        else
            return 0
        fi
        if ((threads > loaded_threads)); then
            threads_from="$threads_from; $why, was $threads, capped"
            threads="$loaded_threads"
            export NEXTEST_TEST_THREADS="$threads"
        fi
        echo "$1: $why: nextest threads at most $loaded_threads" >&2
    }
'''

# THE ONE JUNIT REPORT PATH, read by the gate ledger, the timings row and the stress verdict.
# nextest writes it under its store, which `[store] dir` in `.config/nextest.toml` pins relative
# to the WORKSPACE ROOT, in a directory named after the selected profile: NEXTEST_PROFILE moves
# it (`rust-linux` selects `linux`), CARGO_TARGET_DIR moves cargo's build output and never this
# file. It is shell text, relative to the checkout the lane runs in. `tests/it/gate.rs` refuses a
# drift between this line and the nextest config.
NEXTEST_JUNIT := "target/nextest/${NEXTEST_PROFILE:-default}/junit.xml"

# THE RESULT OF ONE RUN (`REPEAT`): `<whole or subset> <head> <tree>`, then one line for each test it
# repeated, none for a run without repeats. Every `just` process makes a fresh id and passes it to its
# children in `AE_REPEAT_RUN`. The lane writes its result for the process that started it
# (`REPEAT_CALLER`), and a recipe reads only the result that its own child wrote (`REPEAT_RECORD`), so
# neither another run nor an exported value can replace it. `rust-check` and `test-macos` hand the
# result on to their own caller, which `release-proof` reads. The lane removes the id from the
# environment of the tests. A run whose result is missing gets no receipt.
export AE_REPEAT_RUN := uuid()
REPEAT_RECORD := parent_directory(NEXTEST_JUNIT) + "/ae-repeats-" + AE_REPEAT_RUN
REPEAT_CALLER := if env("AE_REPEAT_RUN", "") =~ '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$' { parent_directory(NEXTEST_JUNIT) + "/ae-repeats-" + env("AE_REPEAT_RUN", "") } else { "" }

# THE GATE LEDGER (P1d): what a whole green gate cost, in test-seconds, so a slice
# that adds ten minutes of waiting shows in the next report instead of surfacing a
# month later. After nextest AND the doctests passed, a WHOLE run (no filter) of
# the test lane reads the JUnit report nextest wrote (`.config/nextest.toml`
# `[profile.default.junit]`, no new dependency; the lane deletes the old file
# first, so a crashed run cannot be read as a new one) and prints, on stderr:
# the test count, the wall time, the TEST-SECONDS (the sum of the per-test times),
# the THREAD-SECONDS (wall time x threads, so the gap is the time a thread sat
# idle), the 30 slowest tests, and the delta against the previous entry. It then
# appends one tab-separated line to `<main checkout>/.local/gate-ledger.tsv`, found
# like the lane lock (`git rev-parse --git-common-dir`, so a linked worktree writes
# the one ledger). A filtered run prints and writes nothing, and a red run never
# reaches this. THE LEDGER IS A REPORT AND NEVER A FAILURE: every problem (no
# report, no git, an unwritable `.local`) is one `note:` line and the lane's exit
# status stays the gate's.
#
# ledger_report <junit file> <threads>
LEDGER := '''
    ledger_report() {
        local junit="$1" threads="$2" common root ledger rows wall stats head dirty utc prev count sum span
        if [[ ! -f "$junit" || -L "$junit" ]]; then
            echo "note: gate ledger skipped: no JUnit report at $junit" >&2
            return 0
        fi
        rows="$(awk '
            /<testcase / {
                name = ""; cls = ""; secs = 0
                if (match($0, / name="[^"]*"/)) name = substr($0, RSTART + 7, RLENGTH - 8)
                if (match($0, / classname="[^"]*"/)) cls = substr($0, RSTART + 12, RLENGTH - 13)
                if (match($0, / time="[0-9.]+"/)) secs = substr($0, RSTART + 7, RLENGTH - 8)
                printf "%s\t%s\t%s\n", secs, cls, name
            }' "$junit")"
        wall="$(awk '/<testsuites / { if (match($0, / time="[0-9.]+"/)) { print substr($0, RSTART + 7, RLENGTH - 8); exit } }' "$junit")"
        if [[ -z "$rows" || ! "$wall" =~ ^[0-9]+(\.[0-9]+)?$ ]]; then
            echo "note: gate ledger skipped: the JUnit report at $junit names no tests or no wall time" >&2
            return 0
        fi
        stats="$(printf '%s\n' "$rows" | awk -F'\t' -v wall="$wall" -v threads="$threads" 'NF == 3 { n++; sum += $1 } END { printf "%d\t%.1f\t%.1f\t%.1f", n, wall, sum, wall * threads }')"
        IFS=$'\t' read -r count wall sum span <<<"$stats"
        common="$(git rev-parse --git-common-dir 2>/dev/null || true)"
        common="$(cd -P "$common" 2>/dev/null && pwd -P || true)"
        if [[ -z "$common" || "${common##*/}" != .git ]]; then
            echo "note: gate ledger skipped: not inside a git checkout" >&2
            return 0
        fi
        root="${common%/.git}"
        ledger="$root/.local/gate-ledger.tsv"
        head="$(git rev-parse --short HEAD 2>/dev/null || echo none)"
        dirty=clean
        [[ -z "$(git status --porcelain 2>/dev/null || true)" ]] || dirty=dirty
        utc="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
        prev=""
        if [[ -f "$ledger" && ! -L "$ledger" ]]; then
            prev="$(grep -v '^#' "$ledger" 2>/dev/null | tail -n 1 || true)"
        fi
        echo "gate ledger: $count tests, wall ${wall} s on $threads threads" >&2
        echo "gate ledger: test-seconds $sum, thread-seconds $span (the threads ran tests $(awk -v a="$sum" -v b="$span" 'BEGIN { printf "%.1f", (b > 0 ? 100 * a / b : 0) }')% of the time)" >&2
        if [[ -n "$prev" ]]; then
            echo "$prev" | awk -F'\t' -v n="$count" -v w="$wall" -v s="$sum" -v t="$span" '
                function pct(now, was) { return was > 0 ? sprintf("%+.1f%%", 100 * (now - was) / was) : "n/a" }
                { printf "gate ledger: delta vs %s (%s %s): tests %+d, wall %+.1f s (%s), test-seconds %+.1f (%s), thread-seconds %+.1f (%s)\n", $1, $2, $3, n - $5, w - $6, pct(w, $6), s - $7, pct(s, $7), t - $8, pct(t, $8) }' >&2
        else
            echo "gate ledger: first entry, no earlier run to compare" >&2
        fi
        echo "gate ledger: the 30 slowest tests (seconds, binary, test)" >&2
        { printf '%s\n' "$rows" | sort -t "$(printf '\t')" -k1,1nr | head -n 30 | awk -F'\t' '{ printf "  %9.3f  %s  %s\n", $1, $2, $3 }' >&2; } || true
        if ! mkdir -p "$root/.local" 2>/dev/null || [[ -L "$ledger" ]]; then
            echo "note: gate ledger entry not written: $root/.local is not usable" >&2
            return 0
        fi
        if [[ ! -e "$ledger" ]]; then
            printf '# utc\thead\ttree\tthreads\ttests\twall_s\ttest_s\tthread_s\n' >"$ledger" 2>/dev/null || true
        fi
        if printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$utc" "$head" "$dirty" "$threads" "$count" "$wall" "$sum" "$span" >>"$ledger" 2>/dev/null; then
            echo "gate ledger: appended to $ledger" >&2
        else
            echo "note: gate ledger entry not written: $ledger is not writable" >&2
        fi
        return 0
    }
'''

# REPEATS OF FAILED TESTS, in the bare whole run (`just test`) and in `just test-macos` only. When
# nextest ends with status 100 and its complete report holds exactly the tests of the selection with
# one to three plain failures (`test failure with exit code 101`), each failed test runs three more
# times alone and must pass each time. Then the run goes on as after a green nextest. Anything else
# ends with the status of nextest and one `repeat: refused: <why>` line: a timeout, an abort, a
# signal, a failure that leaked, a fourth failure, a skipped or missing test, or a checkout that was
# not clean when the run started. The first repeat that does not pass ends the lane with status 100;
# a signal keeps its own status.
#
# Which lane may repeat is its name: `test` without arguments and `test-subset`. `test-once` is `test`
# without repeats. No environment variable opens or closes it.
#
# The run and each repeat write a report of their own in the lane's scratch, through a copy of
# `.config/nextest.toml` with another `path` for the report: another run in this checkout can neither
# supply nor replace it. The lane puts the report of the first run at `NEXTEST_JUNIT` when it ends. The copy for the
# repeats also marks a test that leaks a handle as failed. In the first run a test that passes and
# leaks is a pass, as in every run without repeats: the report shows no difference.
#
# The repeats prove the same build: HEAD, the tree and its cleanliness are checked before every
# repeat and after the last one, and the sha256 of every test binary and of the product binary is
# taken before the first repeat and after the last one. `REPEAT_RECORD` is the result for the
# receipt, with or without repeats. `.config/nextest.toml` holds no retries and no timeout that
# counts as a pass, because the report could not show either; the lane clears the two variables of
# nextest that could add them.
#
# bash 3.2 safe (a Mac's /bin/bash). The perl texts hold no single quote.
REPEAT := REPEAT_NAMES + '''
    # repeat_reader <report> <list>: the report holds exactly the listed tests, each passed or
    # plainly failed. It prints their number, then the failed names in C order; else exit 1 with the reason.
    repeat_reader='
        use strict; use warnings;
        sub deny { print "$_[0]\n"; exit 1 }
        my ($report, $list) = @ARGV;
        my (%want, %seen, @failed, @stack);
        open(my $l, "<:raw", $list) or deny("the list of tests cannot be read");
        while (my $line = <$l>) {
            chomp $line;
            $line =~ /^[!-~]+ [!-~]+$/ or deny("the list of tests holds a line that is not one binary id and one test name");
            $want{$line}++ and deny("the list of tests names one test twice: $line");
        }
        %want or deny("the list of tests is empty");
        open(my $r, "<:raw", $report) or deny("the report cannot be read");
        my $x = do { local $/; <$r> };
        defined $x && $x =~ /\A<\?xml version="1\.0" encoding="UTF-8"\?>\s*/gc or deny("the report does not start as XML");
        my $chars = $x;
        my $allowed = sub { my $c = shift; $c == 9 || $c == 10 || $c == 13 || $c >= 0x20 && $c <= 0xD7FF || $c >= 0xE000 && $c <= 0xFFFD || $c >= 0x10000 && $c <= 0x10FFFF };
        utf8::decode($chars) && $chars !~ /[^\x09\x0a\x0d\x20-\x{d7ff}\x{e000}-\x{fffd}\x{10000}-\x{10ffff}]/ or deny("the report holds a character that XML does not allow");
        while ($chars =~ /&#(?:x([0-9A-Fa-f]{1,6})|([0-9]{1,7}));/g) {
            $allowed->(defined $1 ? hex($1) : $2) or deny("the report holds a character that XML does not allow");
        }
        my $plain = sub { $_[0] !~ /&(?!(?:amp|lt|gt|quot|apos|#[0-9]{1,7}|#x[0-9A-Fa-f]{1,6});)/ && index($_[0], "]]>") < 0 };
        my @totals = qw(tests skipped disabled failures errors);
        my %may = (testsuites => [qw(name uuid timestamp time), @totals], testsuite => [qw(name timestamp time), @totals],
            testcase => [qw(name classname timestamp time)], failure => [qw(message type)], "system-out" => [], "system-err" => []);
        my %prose = map { $_ => 1 } qw(failure system-out system-err);
        my %inside = (testsuites => "", testsuite => "testsuites", testcase => "testsuite",
            failure => "testcase", "system-out" => "testcase", "system-err" => "testcase");
        my ($root, $suite, $case, $sum, $failures) = (undef, undef, undef, 0, 0);
        my $totals = sub {
            my ($what, $at, $tests, $bad) = @_;
            for (["tests", $tests], ["failures", $bad], ["errors", 0]) {
                my ($key, $n) = @$_;
                defined $at->{$key} && $at->{$key} eq $n or deny("the $key total of $what does not agree with its cases");
            }
            for (qw(skipped disabled)) {
                !defined $at->{$_} || $at->{$_} eq "0" or deny("the $_ total of $what is not 0");
            }
        };
        while (pos($x) < length $x) {
            if ($x =~ /\G([^<]+)/gc) {
                my $text = $1;
                $plain->($text) or deny("the report is cut short or is not well-formed");
                @stack && $prose{$stack[-1][0]} || $text !~ /\S/ or deny("the report holds text out of place");
            } elsif ($x =~ /\G<\/([A-Za-z-]+)\s*>/gc) {
                @stack && $stack[-1][0] eq $1 or deny("the report closes <$1> out of place");
                my $at = pop(@stack)->[1];
                if ($1 eq "testcase") {
                    $at->{bad} > 1 and deny("a test has two failures: $case");
                    $suite->{n}++;
                    if ($at->{bad}) { push @failed, $case; $suite->{bad}++ }
                } elsif ($1 eq "testsuite") {
                    $totals->("the suite $at->{name}", $at, $at->{n}, $at->{bad});
                    $sum += $at->{n}; $failures += $at->{bad};
                } elsif ($1 eq "testsuites") {
                    $totals->("the report", $at, $sum, $failures);
                }
            } elsif ($x =~ /\G<([A-Za-z-]+)((?:\s+[A-Za-z:_-]+="[^"<]*")*)\s*(\/?)>/gc) {
                my ($tag, $text, $empty) = ($1, $2, $3);
                my %at;
                while ($text =~ /\s+([A-Za-z:_-]+)="([^"]*)"/g) {
                    exists $at{$1} and deny("the report repeats the attribute $1");
                    $at{$1} = $2;
                }
                !exists $at{n} && !exists $at{bad} or deny("the report marks <$tag> with an unknown attribute");
                @at{qw(n bad)} = (0, 0);
                my $over = @stack ? $stack[-1][0] : "";
                exists $inside{$tag} && $inside{$tag} eq $over or deny("the report marks a test with <$tag>, which is neither a pass nor a plain failure");
                my %known = map { $_ => 1 } qw(n bad), @{$may{$tag}};
                for (sort keys %at) {
                    $known{$_} or deny("the report marks <$tag> with $_, which is neither a pass nor a plain failure");
                    $plain->($at{$_}) or deny("the report is cut short or is not well-formed");
                }
                if ($tag eq "testsuites") {
                    $root++ and deny("the report has two roots");
                } elsif ($tag eq "testsuite") {
                    defined $at{name} or deny("a suite of the report has no name");
                    $suite = \%at;
                } elsif ($tag eq "testcase") {
                    defined $at{name} && defined $at{classname} && $at{classname} eq $suite->{name} or deny("a test of the report does not name its binary");
                    $case = "$at{classname} $at{name}";
                    $seen{$case}++ and deny("the report holds a test twice: $case");
                    $want{$case} or deny("the report holds a test outside the selection: $case");
                } elsif ($tag eq "failure") {
                    my $type = defined $at{type} ? $at{type} : "no type";
                    $type eq "test failure with exit code 101" or deny("not a plain failure: $case ($type)");
                    $stack[-1][1]{bad}++;
                }
                if ($empty) {
                    $tag eq "testcase" and $suite->{n}++;
                    $tag eq "testsuite" and $totals->("the suite $at{name}", \%at, 0, 0);
                    $tag eq "testsuites" and $totals->("the report", \%at, 0, 0);
                } else {
                    push @stack, [$tag, \%at];
                }
            } else {
                deny("the report is cut short or is not well-formed");
            }
        }
        $root && !@stack or deny("the report is cut short");
        $seen{$_} or deny("the report misses a test of the selection: $_") for sort keys %want;
        print scalar(keys %seen), "\n", map { "$_\n" } sort @failed;
    '
    # repeat_paths <list>: the paths of every test binary and of every product binary, from the JSON list
    # of nextest on stdin. It must hold `ae` and the binary of every test in <list>; else exit 1.
    repeat_paths='
        use strict; use warnings;
        use JSON::PP;
        binmode(STDOUT, ":utf8");
        my $j = do { local $/; <STDIN> };
        my $list = eval { JSON::PP->new->utf8->decode($j) };
        sub hash { ref $_[0] eq "HASH" ? $_[0] : exit 1 }
        sub text { defined $_[0] && !ref $_[0] && length $_[0] && $_[0] !~ /[\x00-\x1f]/ ? $_[0] : exit 1 }
        my $build = hash(hash($list)->{"rust-build-meta"});
        my $target = text($build->{"target-directory"});
        my $tests = hash($list->{"rust-binaries"});
        my $products = hash($build->{"non-test-binaries"});
        my (%path, $ae);
        for my $id (keys %$tests) {
            my $at = hash($tests->{$id});
            text($at->{"binary-id"}) eq $id or exit 1;
            $path{text($at->{"binary-path"})} = 1;
        }
        %path or exit 1;
        open(my $listed, "<", $ARGV[0]) or exit 1;
        while (my $line = <$listed>) {
            $line =~ /^(\S+) \S+$/ && exists $tests->{$1} or exit 1;
        }
        for my $package (keys %$products) {
            ref $products->{$package} eq "ARRAY" or exit 1;
            for my $at (map { hash($_) } @{$products->{$package}}) {
                next if text($at->{kind}) ne "bin-exe";
                my $at_path = text($at->{path});
                $path{$at_path =~ /^\// ? $at_path : "$target/$at_path"} = 1;
                $ae = 1 if text($at->{name}) eq "ae";
            }
        }
        $ae or exit 1;
        print map { "$_\n" } sort keys %path;
    '
    repeat_config=""
    repeat_public=""
    repeat_staged=""
    repeat_off=""
    repeat_passed=()
    repeat_ready=no
    # repeat_config_write <out> <report> [strict]: `.config/nextest.toml` with <report> as the report;
    # strict also fails a test that leaks a handle. 1 when that file has not exactly the lines for it.
    repeat_config_write() {
        [[ "$2" != *[\"\\]* && -f .config/nextest.toml ]] || return 1
        awk -v report="$2" -v strict="${3:-}" '
            /^path = "junit[.]xml"$/ { print "path = \"" report "\""; paths++; next }
            { print }
            strict != "" && $0 == "[profile.default]" { print "leak-timeout = { period = \"200ms\", result = \"fail\" }"; profiles++ }
            END { exit !(paths == 1 && (strict == "" || profiles == 1)) }' .config/nextest.toml >"$1"
    }
    # repeat_prepare <path>: the report of this run goes to the lane's scratch, named by
    # $repeat_config, and to <path> when the lane ends. Without one the run goes on as it is, but a
    # failed test is not repeated.
    repeat_prepare() {
        repeat_public="$1"
        [[ -z "$repeat_record" ]] || rm -f "$repeat_record" 2>/dev/null || { echo "Error: an earlier result cannot be removed: $repeat_record" >&2; exit 1; }
        # nextest reads a relative report path under its own store, and AE_TEST_TMPDIR can be relative.
        repeat_dir="$test_tmux_tmp/repeat"
        [[ "$repeat_dir" == /* ]] || repeat_dir="$PWD/$repeat_dir"
        if mkdir "$repeat_dir" && repeat_config_write "$repeat_dir/first.toml" "$repeat_dir/first.xml"; then
            repeat_config="$repeat_dir/first.toml"
        else
            repeat_off="the nextest config of this checkout gives the run no report of its own"
        fi
        [[ ! -d "$1" ]] || repeat_off="a directory is at the place of the report: $1"
    }
    # repeat_stage: the report of the first run beside its usual place, as $repeat_staged, or 1 when it
    # cannot be copied. The cleanup calls it after its waits and before the scratch goes. Nothing of this
    # run reads the report there.
    repeat_stage() {
        local copy="$repeat_public.$$"
        [[ -n "$repeat_config" && -f "$repeat_dir/first.xml" && ! -L "$repeat_dir/first.xml" ]] || return 0
        if mkdir -p "${repeat_public%/*}" && rm -f "$copy" && cp "$repeat_dir/first.xml" "$copy" && [[ -f "$copy" && ! -L "$copy" ]]; then
            repeat_staged="$copy"
            return 0
        fi
        rm -f "$copy" || true
        echo "note: the report of this run cannot be put at $repeat_public; it stays at $repeat_dir/first.xml until the next lane starts" >&2
        return 1
    }
    # repeat_end <status>: the last act of the lane, and its status. It puts the report in place, then
    # writes the result, which exists only for a run that reached its end. rename(2) and not mv: mv puts
    # the file into a directory of that name and calls it done. A run with repeats is green only with
    # the report of its first run in place.
    repeat_end() {
        local placed=no
        if [[ -n "$repeat_staged" ]]; then
            if perl -e 'exit !rename $ARGV[0], $ARGV[1]' "$repeat_staged" "$repeat_public"; then
                placed=yes
            else
                echo "note: the report of this run cannot be put at $repeat_public; it stays at $repeat_staged" >&2
            fi
        fi
        (($1 == 0)) && [[ "$repeat_ready" == yes ]] || return "$1"
        if ((${#repeat_passed[@]} == 0)); then
            repeat_result || echo "note: the result of this run cannot be written at $repeat_record, so it gets no receipt" >&2
            return 0
        fi
        [[ "$placed" == yes ]] || { repeat_refuse "the report of the first run is not at its place, so its repeats do not count"; return 100; }
        repeat_result "${repeat_passed[@]}" || { echo "repeat: the repeated tests cannot be written at $repeat_record" >&2; return 100; }
    }
    # repeat_result [repeated test...]: the result of this run for its caller; a lane without one has no reader
    repeat_result() {
        local dir="${repeat_record%/*}"
        [[ -n "$repeat_record" ]] || return 0
        mkdir -p "$dir" 2>/dev/null && printf '%s\n' "$repeats ${repeat_begin% *}" ${1+"$@"} 2>/dev/null >"$repeat_record.tmp" && perl -e 'exit !rename $ARGV[0], $ARGV[1]' "$repeat_record.tmp" "$repeat_record" || return 1
        # The results of runs that ended more than a day ago serve nobody.
        find "$dir" -maxdepth 1 -type f -name 'ae-repeats-*' -mtime +1 -exec rm -f {} + 2>/dev/null || true
    }
    # repeat_signalled <status>: a signal ended the step. Another status above 128 is only a failure.
    repeat_signalled() {
        ((nest_signal == 0)) || return 0
        (($1 > 128)) && kill -l "$(($1 - 128))" >/dev/null 2>&1
    }
    repeat_refuse() { echo "repeat: refused: $1" >&2; }
    repeat_steady() {
        local now
        [[ -z "$(git --no-optional-locks status --porcelain --untracked-files=all 2>/dev/null || echo unreadable)" ]] || { repeat_why="the working tree is not clean any more"; return 1; }
        now="$(git rev-parse --verify -q HEAD 2>/dev/null) $(git rev-parse --verify -q 'HEAD^{tree}' 2>/dev/null)" || now=""
        [[ "$now" == "$repeat_start" ]] || { repeat_why="HEAD or the tree moved during the run"; return 1; }
    }
    # repeat_hash <out>: the sha256 of every binary in $repeat_dir/paths
    repeat_hash() {
        local path
        while IFS= read -r path; do
            [[ -f "$path" ]] || return 1
            if command -v sha256sum >/dev/null 2>&1; then sha256sum "$path"; else shasum -a 256 "$path"; fi || return 1
        done <"$repeat_dir/paths" >"$1"
    }
    # repeat_list <out> <nextest list arguments...>: 1 when the list failed, 128 + signal on a signal
    repeat_list() {
        local out="$1" status=0
        shift
        detached nice -n 10 cargo nextest list --locked --all-features "$@" >"$out" 2>"$repeat_dir/list-err" || status=$?
        ((status != 0)) || return 0
        sed 's/^/repeat: list: /' "$repeat_dir/list-err" >&2 || true
        repeat_signalled "$status" || status=1
        return "$status"
    }
    # repeat_tests <start of the run> [nextest arguments...]: the failed tests go to $failed of the caller
    repeat_tests() {
        local state="$1" total=0 count=0 name n status line names="" again="$repeat_dir/again.xml"
        shift
        [[ -z "$repeat_off" ]] || { repeat_refuse "$repeat_off"; return 100; }
        [[ -f "$repeat_dir/first.xml" && ! -L "$repeat_dir/first.xml" ]] || { repeat_refuse "this run left no plain report"; return 100; }
        repeat_start="${state% *}"
        [[ "$state" == *" clean" ]] || { repeat_refuse "the working tree was not clean when the run started"; return 100; }
        repeat_steady || { repeat_refuse "$repeat_why"; return 100; }
        status=0
        repeat_list "$repeat_dir/list" --message-format oneline ${1+"$@"} || status=$?
        ((status <= 1)) || return "$status"
        ((status == 0)) || { repeat_refuse "cargo nextest list failed"; return 100; }
        perl -e "$repeat_reader" "$repeat_dir/first.xml" "$repeat_dir/list" >"$repeat_dir/plan" ||
            { repeat_refuse "$(head -n 1 "$repeat_dir/plan")"; return 100; }
        while IFS= read -r line; do
            if ((total == 0)); then total="$line"; else failed+=("$line"); names="${names:+$names, }$line"; fi
        done <"$repeat_dir/plan"
        count=${#failed[@]}
        ((count >= 1)) || { repeat_refuse "the report names no failed test"; return 100; }
        ((count <= 3)) || { repeat_refuse "$count tests failed, and at most 3 are repeated"; return 100; }
        repeat_names_ok "$names" ", " || { repeat_refuse "a failed test has a name that no receipt can carry"; return 100; }
        repeat_config_write "$repeat_dir/again.toml" "$again" strict || { repeat_refuse "the nextest config of this checkout gives a repeat no report of its own"; return 100; }
        status=0
        repeat_list "$repeat_dir/binaries" --list-type binaries-only --message-format json || status=$?
        ((status <= 1)) || return "$status"
        ((status == 0)) && perl -e "$repeat_paths" "$repeat_dir/list" <"$repeat_dir/binaries" >"$repeat_dir/paths" && repeat_hash "$repeat_dir/before" ||
            { repeat_refuse "the list of binaries is unreadable or misses a binary of this run"; return 100; }
        for name in "${failed[@]}"; do
            printf '%s\n' "$name" >"$repeat_dir/one"
            for n in 1 2 3; do
                repeat_steady || { echo "repeat: stopped: $repeat_why" >&2; return 100; }
                rm -f "$again" || { echo "repeat: stopped: the last report cannot be removed" >&2; return 100; }
                status=0
                detached nice -n 10 cargo nextest run --locked --all-features --config-file "$repeat_dir/again.toml" \
                    --test-threads 1 -E "binary_id(=${name%% *}) & test(=${name#* })" || status=$?
                ! repeat_signalled "$status" || return "$status"
                if ((status != 0)); then echo "repeat: $name: pass $n of 3 failed (nextest ended with status $status)" >&2; return 100; fi
                if [[ ! -f "$again" || -L "$again" ]] ||
                    ! perl -e "$repeat_reader" "$again" "$repeat_dir/one" >"$repeat_dir/plan" || [[ "$(<"$repeat_dir/plan")" != 1 ]]; then
                    echo "repeat: $name: pass $n of 3 failed (its report does not hold exactly this test as passed)" >&2
                    return 100
                fi
                echo "repeat: $name: pass $n of 3" >&2
            done
        done
        repeat_steady || { echo "repeat: stopped: $repeat_why" >&2; return 100; }
        repeat_hash "$repeat_dir/after" && cmp -s "$repeat_dir/before" "$repeat_dir/after" ||
            { echo "repeat: stopped: a test binary or the product binary changed during the repeats" >&2; return 100; }
        echo "repeat: $count of $total tests failed once and passed 3 of 3 repeats: $names" >&2
    }
    # repeat_run <status of nextest> [nextest arguments...]: 0 when the run may go on, else its status.
    # The repeated tests go to $repeat_passed; `repeat_end` writes the result.
    repeat_run() {
        local first="$1" status=0 failed=()
        shift
        [[ "$repeats" != no ]] || return "$first"
        ((first != 0)) || return 0
        if ((first != 100)); then
            repeat_refuse "nextest ended with status $first, and only failed tests (status 100) are repeated"
            return "$first"
        fi
        repeat_tests "$repeat_begin" ${1+"$@"} || status=$?
        ((status == 0)) || return "$status"
        repeat_passed=("${failed[@]}")
    }
'''

# THE LOCAL TIMINGS ROWS (slice 1): what each instrumented recipe run cost, green or red, as one
# tab-separated row in `<main checkout>/.local/timings.tsv`, found like the gate ledger and the
# lane lock (`git rev-parse --git-common-dir`, so a linked worktree writes the one file). It is
# not the gate ledger and not a receipt. `rust-lint`, `rust-fuzz-check` and `rust-deny` call
# `timings_begin <their name>` and `timings_trap` before their first command. The `test` lane
# calls `timings_begin` just before its test commands and `timings_write` from its `cleanup`
# trap; its row names the caller label `AE_TIMINGS_RECIPE` (default `test`) and the kind from
# its own arguments or `AE_TIMINGS_KIND`. A recipe that caps its cargo jobs below
# CARGO_BUILD_JOBS names the cap in `timings_jobs`. One header line, then 18 fields:
#
#   schema utc recipe step seconds exit commit tree os arch host_class cpu cores mem_gib jobs
#   target kind tests
#
# No hostname, user, home path, command line or environment value enters a row, except the
# validated CARGO_BUILD_JOBS and the validated caller seams. `host_class` is derived as
# `<os>-<arch>-<cores>c`; a valid one-line `.local/timings.host` overrides it. AE_TIMINGS=off
# (set by the gate tests that run a recipe in the real checkout) writes nothing and says nothing.
#
# A 0 IS GREEN ONLY AFTER `timings_done`. A signal outside a `nest` step ends the shell through its
# EXIT trap with the previous command's status, often 0, so a 0 alone does not prove the run ended.
# Each instrumented recipe and the `test` arm call `timings_done` last; it records completion and
# returns the status it found, so the recipe's own status stays. The EXIT trap (`timings_exit`) and
# the lane's `cleanup` (`timings_settle`) drop a 0 that came before the marker: that run writes no
# row and says nothing. Any other status is written as it is. The lane writes from its cleanup on
# each exit path, with the status that path exits with.
#
# THE ROW IS A REPORT AND NEVER A FAILURE: every problem is at most one `note: timings row not
# written: <why>` line and a return of 0. `set -e` never fires inside the helper, and every variable
# has a default under `set -u`. The EXIT trap calls no `exit`, so bash keeps the recipe's status, and
# a signal still ends the shell as that signal: the helper installs no signal trap. The file I/O runs
# in a subshell that ignores SIGXFSZ and SIGPIPE, so a file-size limit or a closed stderr fails only
# the row, never the recipe shell. No write follows a symlink. The row is built first and appended by
# one `printf` (no append lock; a row stays under 512 bytes). Past TIMINGS_MAX_BYTES one writer
# rotates the file: the winner of a nonblocking election, the exclusive create of
# `.local/timings.rotate` (`set -C`; uutils `mkdir` 0.10.0 gave two racers success), checks the size
# again and moves the file whole to `.local/timings.old.tsv`; a loser only appends. A stale election
# (a writer killed while it held it) stops rotation until a human removes that file; past 10 minutes
# each over-cap write says so. The header is written once: a mktemp file (mode 0600) holding it is
# hard-linked into place, and the link fails when the file exists. An append between a rotation
# and that link creates the file without its header; every row names its schema, so readers accept
# that. Bash 3.2 safe: no arrays, no mapfile; arithmetic only on validated digits.
TIMINGS := '''
    TIMINGS_MAX_BYTES=4194304
    timings_header=$'# ae-timings/1\tschema\tutc\trecipe\tstep\tseconds\texit\tcommit\ttree\tos\tarch\thost_class\tcpu\tcores\tmem_gib\tjobs\ttarget\tkind\ttests'
    timings_active=0
    timings_completed=0
    timings_why=""
    timings_jobs=""
    timings_tests=""
    # timings_count <report>: the number of tests in the report of a whole run, for its row
    timings_count() {
        [[ -n "$1" && -f "$1" && ! -L "$1" ]] || return 0
        timings_tests="$(awk '/<testsuites / { if (match($0, / tests="[0-9]+"/)) print substr($0, RSTART + 8, RLENGTH - 9); exit }' "$1" 2>/dev/null || true)"
    }
    timings_note() { echo "note: timings row not written: $1" >&2; }
    timings_begin() { timings_facts "$@" || true; return 0; }
    timings_trap() { trap 'timings_exit $?' EXIT; }
    timings_done() {
        local status=$?
        timings_completed=1
        return "$status"
    }
    timings_settle() {
        if [[ "${1:-}" == 0 && "${timings_completed:-0}" != 1 ]]; then timings_active=0; fi
        return 0
    }
    timings_exit() {
        timings_settle "${1:-}"
        timings_write "${1:-}"
    }
    timings_write() {
        [[ "${timings_active:-0}" == 1 ]] || return 0
        timings_active=0
        (trap '' XFSZ PIPE; timings_append "$@") || true
        return 0
    }
    timings_facts() {
        local raw common os arch norm cores class cpu mem t=$'\t'
        timings_active=0
        timings_completed=0
        [[ "${AE_TIMINGS:-}" != off ]] || return 0
        timings_active=1
        timings_why=""
        timings_secs0=$SECONDS
        timings_row_recipe="${1:-}"
        [[ "$timings_row_recipe" =~ ^[a-z][a-z0-9-]{0,31}$ ]] || timings_row_recipe=test
        timings_row_kind="${2:-}"
        case "$timings_row_kind" in whole | subset | filtered) ;; *) timings_row_kind=- ;; esac
        timings_utc="$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || true)"
        if [[ ! "$timings_utc" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$ ]]; then
            timings_why="the start time cannot be read"
            return 0
        fi
        common="$(git rev-parse --git-common-dir 2>/dev/null || true)"
        [[ -z "$common" ]] || common="$(cd -P "$common" 2>/dev/null && pwd -P || true)"
        if [[ -z "$common" || "${common##*/}" != .git ]]; then
            timings_why="not inside a git checkout"
            return 0
        fi
        timings_root="${common%/.git}"
        timings_commit="$(git rev-parse --short HEAD 2>/dev/null || true)"
        [[ "$timings_commit" =~ ^[0-9a-f]{7,40}$ ]] || timings_commit=-
        if raw="$(git --no-optional-locks status --porcelain 2>/dev/null)"; then
            timings_tree=dirty
            [[ -n "$raw" ]] || timings_tree=clean
        else
            timings_tree=-
        fi
        os="$(uname -s 2>/dev/null || true)"
        case "$os" in Darwin) os=macos ;; Linux) os=linux ;; *) os=unknown ;; esac
        arch="$(uname -m 2>/dev/null || true)"
        [[ "$arch" =~ ^[a-z0-9_]{1,16}$ ]] || arch=unknown
        cores="$(getconf _NPROCESSORS_ONLN 2>/dev/null || true)"
        [[ "$cores" =~ ^[1-9][0-9]{0,3}$ ]] || cores=-
        case "$arch" in x86_64 | amd64) norm=x64 ;; arm64 | aarch64) norm=arm64 ;; *) norm="" ;; esac
        class=unknown
        if [[ "$os" != unknown && -n "$norm" && "$cores" != - ]]; then class="$os-$norm-${cores}c"; fi
        raw="$timings_root/.local/timings.host"
        if [[ ! -L "$timings_root/.local" && -f "$raw" && ! -L "$raw" ]]; then
            raw="$(head -c 64 "$raw" 2>/dev/null || true)"
            if [[ "$raw" =~ ^[a-z][a-z0-9-]{0,23}$ ]]; then class="$raw"; fi
        fi
        cpu=""
        mem=-
        case "$os" in
            macos)
                cpu="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || true)"
                raw="$(sysctl -n hw.memsize 2>/dev/null || true)"
                if [[ "$raw" =~ ^[0-9]{1,15}$ ]]; then mem=$((10#$raw / 1073741824)); fi
                ;;
            linux)
                cpu="$(awk '/^(model name|Hardware|Processor)[ \t]*:/ { sub(/^[^:]*:[ \t]*/, ""); print; exit }' /proc/cpuinfo 2>/dev/null || true)"
                raw="$(awk '/^MemTotal:/ { print $2; exit }' /proc/meminfo 2>/dev/null || true)"
                if [[ "$raw" =~ ^[0-9]{1,15}$ ]]; then mem=$((10#$raw / 1048576)); fi
                ;;
        esac
        [[ "$mem" =~ ^[0-9]{1,4}$ ]] || mem=-
        if [[ -n "$cpu" ]]; then cpu="$(printf '%s' "$cpu" | env LC_ALL=C tr -cs ' -~' ' ' 2>/dev/null || true)"; fi
        cpu="${cpu# }"
        cpu="${cpu:0:64}"
        cpu="${cpu% }"
        [[ -n "$cpu" ]] || cpu=unknown
        timings_static="$timings_commit$t$timings_tree$t$os$t$arch$t$class$t$cpu$t$cores$t$mem"
    }
    timings_over_cap() {
        local size
        [[ -f "$1" && ! -L "$1" ]] || return 1
        size="$({ wc -c <"$1"; } 2>/dev/null || true)"
        size="${size//[!0-9]/}"
        [[ "$size" =~ ^[0-9]{1,15}$ ]] && ((10#$size > TIMINGS_MAX_BYTES))
    }
    timings_append() {
        local status="${1:-}" secs cjobs tests dir file old lock why tmp row t=$'\t'
        if [[ -n "${timings_why:-}" ]]; then
            timings_note "$timings_why"
            return 0
        fi
        if [[ ! "$status" =~ ^[0-9]{1,3}$ ]] || ((10#$status > 255)); then
            timings_note "the exit status '$status' is not a status"
            return 0
        fi
        status=$((10#$status))
        secs=$((SECONDS - timings_secs0))
        ((secs >= 0)) || secs=0
        ((secs <= 999999)) || secs=999999
        cjobs="${timings_jobs:-${CARGO_BUILD_JOBS:-}}"
        [[ "$cjobs" =~ ^[1-9][0-9]{0,2}$ ]] || cjobs=-
        tests=-
        if [[ "$timings_row_kind" == whole && "$status" == 0 && "$timings_tests" =~ ^[0-9]{1,9}$ ]]; then tests="$timings_tests"; fi
        dir="$timings_root/.local"
        file="$dir/timings.tsv"
        old="$dir/timings.old.tsv"
        [[ -e "$dir" || -L "$dir" ]] || mkdir "$dir" 2>/dev/null || true
        if [[ -L "$dir" || ! -d "$dir" ]]; then
            timings_note "$dir is a symlink or not a directory"
            return 0
        fi
        if [[ -L "$file" ]] || { [[ -e "$file" ]] && [[ ! -f "$file" ]]; }; then
            timings_note "$file is a symlink or not a regular file"
            return 0
        fi
        if timings_over_cap "$file"; then
            # One rotation per cap: only the election winner moves the file, and only when the file
            # is still over the cap after it won. A loser appends and never waits. The election is an
            # exclusive create, never a `mkdir`: uutils `mkdir` 0.10.0 (Ubuntu 26.04) was seen to report
            # success to two racing callers. Anything already at the path loses: noclobber would open a
            # FIFO and block, and would write through a symlink to a device.
            lock="$dir/timings.rotate"
            if [[ ! -e "$lock" && ! -L "$lock" ]] && (set -C; : >"$lock") 2>/dev/null; then
                why=""
                if timings_over_cap "$file"; then
                    if [[ -L "$old" ]] || { [[ -e "$old" ]] && [[ ! -f "$old" ]]; }; then
                        why="$old is a symlink or not a regular file"
                    elif ! mv -f "$file" "$old" 2>/dev/null; then
                        why="$file could not be moved to $old"
                    fi
                fi
                rm -f "$lock" 2>/dev/null || true
                if [[ -n "$why" ]]; then
                    timings_note "$why"
                    return 0
                fi
            elif [[ -n "$(find "$lock" -maxdepth 0 -mmin +10 2>/dev/null || true)" ]]; then
                echo "note: timings file not rotated: $lock is older than 10 minutes; remove it with rm when no recipe runs" >&2
            fi
        fi
        if [[ ! -e "$file" ]]; then
            if ! tmp="$(mktemp "$dir/.timings.XXXXXX" 2>/dev/null)"; then
                timings_note "$dir is not writable"
                return 0
            fi
            { printf '%s\n' "$timings_header" >"$tmp" && ln "$tmp" "$file"; } 2>/dev/null || true
            rm -f "$tmp" 2>/dev/null || true
            if [[ -L "$file" || ! -f "$file" ]]; then
                timings_note "$file could not be created"
                return 0
            fi
        fi
        row="ae-timings/1$t$timings_utc$t$timings_row_recipe$t-$t$secs$t$status$t$timings_static$t$cjobs${t}unknown$t$timings_row_kind$t$tests"
        if ((${#row} >= 512)); then
            timings_note "the row is longer than 511 bytes"
            return 0
        fi
        if ! { printf '%s\n' "$row" >>"$file"; } 2>/dev/null; then
            timings_note "$file is not writable"
        fi
        return 0
    }
'''

# THE NAMES OF REPEATED TESTS, one grammar for the receipts and the proof line: one to three times
# `<binary id> <test name>` of at most 256 bytes, unique and in C order. Shared by `RECEIPT` and `PROOF`.
REPEAT_NAMES := '''
    # repeat_names_ok <names> <separator>: 0 with their number in $repeat_count
    repeat_names_ok() {
        local LC_ALL=C rest="$1" sep="$2" name last="" re='^[A-Za-z0-9_:-]+ [A-Za-z0-9_:-]+$'
        repeat_count=0
        while :; do
            name="${rest%%"$sep"*}"
            [[ ${#name} -le 256 && "$name" =~ $re ]] || return 1
            [[ -z "$last" || "$last" < "$name" ]] || return 1
            repeat_count=$((repeat_count + 1))
            ((repeat_count <= 3)) || return 1
            [[ "$rest" != "$name" ]] || return 0
            last="$name"
            rest="${rest#*"$sep"}"
        done
    }
'''

# THE GATE RECEIPT (P2): the proof that a WHOLE green gate ran on THIS tree, so a
# release does not run the same nextest a second time. The writer is the tail of
# `rust-check` and the reader is `release`; both interpolate this one helper, so
# the writer and the reader cannot disagree about what a fact is.
#
# A receipt is one file, `<main checkout>/.local/gate-receipts/<tree hash>`: the
# tree hash of the clean committed tree, so it survives a fast-forward merge, and
# the main checkout's `.local` (found like the lane lock), so a gate run in a
# slice worktree is the one a release in the main checkout finds. It holds
# fourteen `key=value` lines in a fixed order, printable ASCII only, one LF each:
#
#   version tree head lock_hash toolchain_pin rustc nextest tmux harness
#   inventory inventory_count scratch host time
#
# `harness` is seven `name=first line of --version` entries (or `name=absent`),
# recorded only: no gate step runs a real harness. `inventory` is the sha256 of the
# sorted `cargo nextest list` lines and `inventory_count` their number.
#
# THE RELEASE REUSES A RECEIPT ONLY WHEN IT PARSES STRICTLY, every deciding fact
# equals its live value (all but `harness` and `time`), and the receipt is not
# newer than now and at most 24 h old. Anything else, a file that is missing,
# unreadable, malformed or stale, is a full gate: a receipt is hostile persisted
# state and a doubtful one never causes a skip. It skips ONLY nextest.
#
# bash 3.2 safe (a Mac's /bin/bash): no associative arrays, no mapfile.
RECEIPT := REPEAT_NAMES + '''
    receipt_keys=(version tree head lock_hash toolchain_pin rustc nextest tmux harness inventory inventory_count scratch host time)
    receipt_harnesses=(claude codex gemini agy grok muse opencode)
    # The merge-gate receipt (`test-affected`, read by `release-proof`): fifteen keys in this order.
    merge_receipt_keys=(kind version tree head base base_tree verdict selected not_selected lock_hash toolchain_pin rustc nextest host time)
    receipt_note() { echo "gate-receipt: $*" >&2; }
    # printable ASCII with no edge blanks: what the strict reader accepts
    receipt_clean() { env LC_ALL=C tr -cd '[:print:]' | sed -e 's/^ *//' -e 's/ *$//'; }
    receipt_sha() {
        if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi
    }
    # the first line a command prints, cut in the shell: a reader that stops
    # early hands the writer a broken pipe under pipefail
    receipt_first() {
        local out
        out="$("$@" 2>/dev/null </dev/null)" || return 1
        printf '%s' "${out%%$'\n'*}" | receipt_clean
    }
    # the main checkout's root, from `git rev-parse --git-common-dir`
    receipt_root() {
        local common
        common="$(cd -P "$1" 2>/dev/null && pwd -P)" || return 1
        [[ "${common##*/}" == .git ]] || return 1
        printf '%s' "${common%/.git}"
    }
    # the filesystem kind under the lane's scratch base, one token
    receipt_scratch() {
        local dir="${AE_TEST_TMPDIR:-/tmp}" kind="" point
        if [[ "$(uname -s)" == Darwin ]]; then
            point="$(df -P "$dir" 2>/dev/null | awk 'NR == 2 { print $NF }')" || point=""
            kind="$(mount 2>/dev/null | awk -v mp="$point" '
                { p = index($0, " on "); q = index($0, " (")
                  if (p > 0 && q > p && substr($0, p + 4, q - p - 4) == mp) { s = substr($0, q + 2); sub(/[,)].*/, "", s); print s; exit } }')" || kind=""
        else
            kind="$(df -T -P "$dir" 2>/dev/null | awk 'NR == 2 { print $2 }')" || kind=""
        fi
        kind="$(printf '%s' "$kind" | tr -cd '[:alnum:]._-')"
        printf '%s' "${kind:-unknown}"
    }
    # one harness' version for the record, bounded: a binary that hangs must not hang the gate
    receipt_harness_version() {
        local bound out
        command -v "$1" >/dev/null 2>&1 || { printf 'absent'; return 0; }
        bound="$(command -v timeout || command -v gtimeout || true)"
        [[ -n "$bound" ]] || { printf 'unknown'; return 0; }
        out="$("$bound" 5 "$1" --version 2>/dev/null </dev/null)" || out=""
        out="$(printf '%s' "${out%%$'\n'*}" | receipt_clean | tr ';' ',')"
        printf '%s' "${out:-unknown}"
    }
    # receipt_fact <key>: the LIVE value of one fact in $fact, or return 1 with $receipt_why
    receipt_fact() {
        local name
        receipt_why=""
        fact=""
        case "$1" in
            version)
                fact=1
                [[ -z "${receipt_repeated:-}" ]] || fact=2
                ;;
            tree) fact="$(git rev-parse 'HEAD^{tree}' 2>/dev/null)" || fact="" ;;
            head) fact="$(git rev-parse HEAD 2>/dev/null)" || fact="" ;;
            lock_hash) fact="$(receipt_sha Cargo.lock 2>/dev/null | cut -d' ' -f1)" || fact="" ;;
            toolchain_pin) fact="$(receipt_sha rust-toolchain.toml 2>/dev/null | cut -d' ' -f1)" || fact="" ;;
            rustc) fact="$(receipt_first rustc --version)" || fact="" ;;
            nextest) fact="$(receipt_first cargo nextest --version)" || fact="" ;;
            tmux) fact="$(receipt_first tmux -V)" || fact="" ;;
            os) fact="$(receipt_first uname -s)" || fact="" ;;
            arch) fact="$(receipt_first uname -m)" || fact="" ;;
            subset_hash) fact="$(receipt_sha .config/macos-subset 2>/dev/null | cut -d' ' -f1)" || fact="" ;;
            harness)
                for name in "${receipt_harnesses[@]}"; do
                    fact="${fact:+$fact;}$name=$(receipt_harness_version "$name")"
                done
                ;;
            inventory) if receipt_inventory; then fact="$receipt_inv"; fi ;;
            inventory_count) if receipt_inventory; then fact="$receipt_inv_count"; fi ;;
            scratch) fact="$(receipt_scratch)" || fact="" ;;
            host) fact="$(receipt_first hostname -s)" || fact="" ;;
            time) fact="$(date -u +%Y-%m-%dT%H:%M:%SZ)" || fact="" ;;
        esac
        if [[ -z "$fact" ]]; then
            [[ -n "$receipt_why" ]] || receipt_why="the live $1 fact cannot be read"
            return 1
        fi
    }
    # the whole receipt for the live tree, or return 1 naming the fact that cannot be read
    receipt_body() {
        local key out=""
        for key in "${receipt_keys[@]}"; do
            receipt_fact "$key" || return 1
            out="$out$key=$fact"$'\n'
        done
        receipt_repeat_lines || return 1
        printf '%s%s' "$out" "$receipt_tail"
    }
    # receipt_repeats <result> <whole or subset> <head> <tree>: the tests that this run repeated,
    # `;`-joined, in $receipt_repeated, empty for none. The result file of the run must exist and name
    # this kind, HEAD and tree; else 1 with $receipt_why: repeats are never dropped in silence.
    receipt_repeats() {
        local line n=0 names=""
        receipt_repeated=""
        receipt_why="the lane left no result of this run at $1"
        [[ -f "$1" && ! -L "$1" && -r "$1" ]] || return 1
        receipt_why="the result $1 does not fit this run"
        while IFS= read -r line || [[ -n "$line" ]]; do
            n=$((n + 1))
            if ((n == 1)); then
                [[ "$line" == "$2 $3 $4" ]] || return 1
            else
                names="${names:+$names;}$line"
            fi
        done <"$1"
        ((n == 1)) || repeat_names_ok "$names" ";" || return 1
        ((n >= 1)) || return 1
        receipt_why=""
        receipt_repeated="$names"
    }
    # receipt_repeats_up <result> <path of the caller, or nothing>: the same result for the caller
    receipt_repeats_up() {
        [[ -n "$2" && -f "$1" && ! -L "$1" ]] || return 0
        cp "$1" "$2.tmp" && mv -f "$2.tmp" "$2" || echo "note: the result of this run cannot be handed to its caller at $2" >&2
    }
    # the two last lines of a version 2 receipt in $receipt_tail, empty for none. The shell builds
    # them itself: a command substitution would fork a child of this shell for text it already holds.
    receipt_repeat_lines() {
        receipt_tail=""
        [[ -n "${receipt_repeated:-}" ]] || return 0
        repeat_names_ok "$receipt_repeated" ";" || { receipt_why="the repeated tests of this run have no valid names"; return 1; }
        printf -v receipt_tail 'repeated=%s\nrepeated_tests=%s\n' "$repeat_count" "$receipt_repeated"
    }
    # UTC YYYY-MM-DDTHH:MM:SSZ to epoch seconds; nothing when it is not a real instant
    receipt_epoch() {
        env LC_ALL=C awk -v t="$1" 'BEGIN {
            if (t !~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z$/) exit
            y = substr(t, 1, 4) + 0; m = substr(t, 6, 2) + 0; d = substr(t, 9, 2) + 0
            h = substr(t, 12, 2) + 0; mi = substr(t, 15, 2) + 0; s = substr(t, 18, 2) + 0
            if (y < 1970 || m < 1 || m > 12 || h > 23 || mi > 59 || s > 60) exit
            leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
            dim = (m == 2) ? (leap ? 29 : 28) : ((m == 4 || m == 6 || m == 9 || m == 11) ? 30 : 31)
            if (d < 1 || d > dim) exit
            if (m <= 2) y--
            era = int(y / 400); yoe = y - era * 400
            doy = int((153 * ((m + 9) % 12) + 2) / 5) + d - 1
            doe = yoe * 365 + int(yoe / 4) - int(yoe / 100) + doy
            printf "%d", (era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60 + s
        }'
    }
    # does <value> satisfy the grammar of <key>?
    receipt_value_ok() {
        local key="$1" value="$2" re i name part rest
        case "$key" in
            kind) [[ "$value" == "${receipt_kind:-macos-subset}" ]] ;;
            version) [[ "$value" == 1 || ( "$value" == 2 && "${receipt_kind:-}" != merge-gate ) ]] ;;
            repeated) [[ "$value" == [1-3] ]] ;;
            repeated_tests) repeat_names_ok "$value" ";" && [[ "$repeat_count" == "$r_repeated" ]] ;;
            verdict) [[ "$value" == subset || "$value" == whole ]] ;;
            selected) re='^(all|0|[1-9][0-9]{0,8})$'; [[ "$value" =~ $re ]] ;;
            not_selected) re='^(0|[1-9][0-9]{0,8})$'; [[ "$value" =~ $re ]] ;;
            tree | head | base | base_tree) re='^[0-9a-f]{40}$'; [[ "$value" =~ $re ]] ;;
            lock_hash | toolchain_pin | inventory | subset_hash) re='^[0-9a-f]{64}$'; [[ "$value" =~ $re ]] ;;
            inventory_count) re='^(0|[1-9][0-9]{0,17})$'; [[ "$value" =~ $re ]] ;;
            time) [[ -n "$(receipt_epoch "$value")" ]] ;;
            os) [[ "$value" == Darwin ]] ;;
            rustc | nextest | tmux | scratch | host | arch) [[ -n "$value" && "$value" != " "* && "$value" != *" " ]] ;;
            harness)
                i=0
                rest="$value"
                for name in "${receipt_harnesses[@]}"; do
                    i=$((i + 1))
                    if ((i < ${#receipt_harnesses[@]})); then
                        [[ "$rest" == *";"* ]] || return 1
                        part="${rest%%;*}"
                        rest="${rest#*;}"
                    else
                        part="$rest"
                        [[ "$part" != *";"* ]] || return 1
                    fi
                    [[ "$part" == "$name="?* ]] || return 1
                done
                ;;
            *) return 1 ;;
        esac
    }
    # THE STRICT READER: receipt_parse <file> leaves every value in r_<key> and returns 0,
    # or returns 1 with $receipt_why (missing, unreadable, malformed ...). Exactly the
    # fourteen keys, once each, in order, one non-blank line apiece. `version=2` is a run that
    # repeated failed tests: the same keys, then `repeated` and `repeated_tests` as the last two, in
    # at most 8192 bytes. Version 1 leaves both values empty.
    receipt_parse() {
        local file="$1" line key value n=0 stray keys=("${receipt_keys[@]}")
        receipt_why=""
        r_repeated=""
        r_repeated_tests=""
        if [[ ! -e "$file" && ! -L "$file" ]]; then receipt_why="missing"; return 1; fi
        if [[ -L "$file" || ! -f "$file" || ! -r "$file" ]]; then receipt_why="unreadable"; return 1; fi
        if [[ ! -s "$file" ]]; then receipt_why="malformed: the receipt is empty"; return 1; fi
        stray="$(env LC_ALL=C tr -d '[:print:]\n' <"$file" | wc -c | tr -d ' ')" || stray=1
        if [[ "$stray" != 0 ]]; then receipt_why="malformed: bytes outside printable ASCII and LF"; return 1; fi
        while IFS= read -r line || [[ -n "$line" ]]; do
            if ((n >= ${#keys[@]})); then receipt_why="malformed: more than ${#keys[@]} lines"; return 1; fi
            key="${keys[$n]}"
            if [[ "$line" != "$key="* ]]; then receipt_why="malformed: line $((n + 1)) is not $key=..."; return 1; fi
            value="${line#"$key="}"
            if ! receipt_value_ok "$key" "$value"; then receipt_why="malformed: the value of $key breaks its grammar"; return 1; fi
            printf -v "r_$key" '%s' "$value"
            if [[ "$key" == version && "$value" == 2 ]]; then
                keys+=(repeated repeated_tests)
                if (($(env LC_ALL=C wc -c <"$file") > 8192)); then receipt_why="larger than 8192 bytes"; return 1; fi
            fi
            n=$((n + 1))
        done <"$file"
        if ((n != ${#keys[@]})); then receipt_why="malformed: $n lines, not ${#keys[@]}"; return 1; fi
    }
    # THE MATCH: receipt_match <file> returns 0 when the receipt may stand in for nextest,
    # else 1 with $receipt_why. On a match $receipt_age is its age in seconds. The cheap
    # facts first and the inventory last, so a receipt that already fails never pays for
    # `cargo nextest list`.
    receipt_match() {
        local key name stamp now
        receipt_parse "$1" || return 1
        for key in tree head lock_hash toolchain_pin rustc nextest tmux scratch host; do
            receipt_fact "$key" || return 1
            name="r_$key"
            if [[ "$fact" != "${!name}" ]]; then receipt_why="$key differs (receipt: ${!name}; now: $fact)"; return 1; fi
        done
        stamp="$(receipt_epoch "$r_time")"
        now="$(date -u +%s)"
        receipt_age=$((now - stamp))
        if ((receipt_age < 0)); then receipt_why="the receipt is dated in the future"; return 1; fi
        if ((receipt_age > 86400)); then receipt_why="stale: $((receipt_age / 3600)) h old, the limit is 24 h"; return 1; fi
        for key in inventory inventory_count; do
            receipt_fact "$key" || return 1
            name="r_$key"
            if [[ "$fact" != "${!name}" ]]; then receipt_why="$key differs (receipt: ${!name}; now: $fact)"; return 1; fi
        done
    }
    # THE MERGE-GATE READER: merge_receipt_parse <file> leaves the fifteen values in r_<key>, or
    # returns 1 with $receipt_why. At most 8192 bytes and exactly fifteen LF-terminated lines, then
    # the strict reader above with the merge-gate keys and `kind=merge-gate`. A whole verdict
    # names `selected=all` and `not_selected=0`; a subset names two counts whose sum, the
    # selector's integration total, is at most 999999999.
    merge_receipt_parse() {
        local receipt_keys=("${merge_receipt_keys[@]}") receipt_kind=merge-gate counts lines size
        receipt_why=""
        if [[ ! -e "$1" && ! -L "$1" ]]; then receipt_why="missing"; return 1; fi
        if [[ -L "$1" || ! -f "$1" || ! -r "$1" ]]; then receipt_why="unreadable: not a plain readable file"; return 1; fi
        counts="$(env LC_ALL=C wc -lc <"$1")" || { receipt_why="unreadable: wc -lc exited $?"; return 1; }
        read -r lines size <<<"$counts"
        if ((size > 8192)); then receipt_why="larger than 8192 bytes"; return 1; fi
        if ((lines != ${#receipt_keys[@]})); then
            receipt_why="malformed: expected ${#receipt_keys[@]} LF-terminated lines"
            return 1
        fi
        receipt_parse "$1" || return 1
        if [[ "$r_verdict" == whole ]]; then
            if [[ "$r_selected" != all || "$r_not_selected" != 0 ]]; then
                receipt_why="malformed: a whole verdict names selected=all and not_selected=0"
                return 1
            fi
        elif [[ "$r_selected" == all ]]; then
            receipt_why="malformed: a subset verdict names a count of selected tests"
            return 1
        elif ((r_selected + r_not_selected > 999999999)); then
            receipt_why="malformed: the selected and not selected counts sum above 999999999"
            return 1
        fi
    }
'''

# THE TEST INVENTORY of a whole receipt, apart from RECEIPT because it is the one helper that starts cargo: a
# recipe that only READS receipts includes RECEIPT alone and stays a recipe that compiles nothing.
RECEIPT_INVENTORY := '''
    # the test inventory, listed once per shell: receipt_inv (sha256) and receipt_inv_count
    receipt_inventory() {
        local list
        [[ -z "${receipt_inv:-}" ]] || return 0
        list="$(cargo nextest list --locked --all-features --message-format oneline 2>/dev/null | env LC_ALL=C sort)" || list=""
        if [[ -z "$list" ]]; then
            receipt_why="cargo nextest list printed no tests"
            return 1
        fi
        receipt_inv="$(printf '%s\n' "$list" | receipt_sha | cut -d' ' -f1)"
        receipt_inv_count="$(printf '%s\n' "$list" | wc -l | tr -d ' ')"
    }
'''

# THE MAC SUBSET MANIFEST READER of `just test-macos`. It renders exactly the filterset the
# guard renders (`filterset` in tests/it/gate/macos_subset.rs, which a frozen spec compares
# with this output), and it refuses what the guard's parser refuses: a byte outside printable
# ASCII, tab and LF, a line of no known kind, a `history` line without an issue number, and a
# manifest without exactly one `unit` line. Line kinds, `#` starting a comment:
#
#   unit                                  every unit test: kind(lib) | kind(bin)
#   module <path>                         an integration module and everything under it
#   test <path>                           one integration test, exactly
#   helper <file>::<item> = <test>        an explicit pin for a shared boundary helper
#   history <path> # <issue>              a Mac-only regression, as a module and as a test
#
# bash 3.2 safe (a Mac's /bin/bash): no associative arrays, no mapfile, no empty "${a[@]}".
SUBSET := '''
    # subset_render <manifest>: the filterset in $subset_filterset, or return 1 with $subset_why
    subset_render() {
        local file="$1" raw body comment issue n=0 units=0 stray modules="" exact="" seen_mod="|" seen_exact="|" terms=""
        local words=()
        local path_re='^[A-Za-z_][A-Za-z0-9_]*(::[A-Za-z_][A-Za-z0-9_]*)*$'
        local item_re='^[A-Za-z0-9_./-]+[.]rs::[A-Za-z_][A-Za-z0-9_]*(::[A-Za-z_][A-Za-z0-9_]*)*$'
        local issue_re='^[0-9]+$'
        subset_why=""
        subset_filterset=""
        if [[ ! -f "$file" || ! -r "$file" ]]; then subset_why="$file is missing or unreadable"; return 1; fi
        stray="$(env LC_ALL=C tr -d '[:print:]\t\n' <"$file" | wc -c | tr -d ' ')" || stray=1
        if [[ "$stray" != 0 ]]; then subset_why="$file holds bytes outside printable ASCII, tab and LF"; return 1; fi
        subset_module() { [[ "$seen_mod" == *"|$1|"* ]] || { seen_mod="$seen_mod$1|"; modules="${modules:+$modules|}$1"; }; }
        subset_exact() { [[ "$seen_exact" == *"|$1|"* ]] || { seen_exact="$seen_exact$1|"; exact="${exact:+$exact | }test(=$1)"; }; }
        while IFS= read -r raw || [[ -n "$raw" ]]; do
            n=$((n + 1))
            body="${raw%%#*}"
            comment=""
            if [[ "$raw" == *"#"* ]]; then comment="${raw#*#}"; fi
            read -r -a words <<<"$body" || true
            if ((${#words[@]} == 0)); then
                continue
            elif [[ "${words[0]}" == unit && ${#words[@]} == 1 ]]; then
                units=$((units + 1))
            elif [[ "${words[0]}" == module && ${#words[@]} == 2 && "${words[1]}" =~ $path_re ]]; then
                subset_module "${words[1]}"
            elif [[ "${words[0]}" == test && ${#words[@]} == 2 && "${words[1]}" =~ $path_re ]]; then
                subset_exact "${words[1]}"
            elif [[ "${words[0]}" == helper && ${#words[@]} == 4 && "${words[1]}" =~ $item_re && "${words[2]}" == "=" && "${words[3]}" =~ $path_re ]]; then
                subset_exact "${words[3]}"
            elif [[ "${words[0]}" == history && ${#words[@]} == 2 && "${words[1]}" =~ $path_re ]]; then
                issue="${comment#"${comment%%[![:space:]]*}"}"
                issue="${issue%"${issue##*[![:space:]]}"}"
                if [[ ! "$issue" =~ $issue_re ]]; then subset_why="line $n: a history line needs its issue number after #: $raw"; return 1; fi
                subset_module "${words[1]}"
                subset_exact "${words[1]}"
            else
                subset_why="line $n is not a manifest line: $raw"
                return 1
            fi
        done <"$file"
        if ((units != 1)); then subset_why="$file needs exactly one unit line, found $units"; return 1; fi
        if [[ -n "$modules" ]]; then terms="test(/^($modules)::/)"; fi
        if [[ -n "$exact" ]]; then terms="${terms:+$terms | }$exact"; fi
        subset_filterset="kind(lib) | kind(bin)"
        if [[ -n "$terms" ]]; then subset_filterset="$subset_filterset | (binary_id(ae::it) & ($terms))"; fi
    }
    # subset_lane: the filterset the lane runs in $subset_run. The guard that keeps the manifest
    # complete runs in this lane whatever the manifest says: a valid sparse manifest that drops
    # `module gate` must not drop the guard from its own lane. The manifest's filterset is OR terms
    # only, so one more term needs no parentheses.
    subset_lane() { subset_run="$subset_filterset | (binary_id(ae::it) & test(/^gate::macos_subset/))"; }
    # subset_committed: $subset_run rendered from HEAD's committed `.config/macos-subset`, or return 1
    # with $subset_why. The working file must hold exactly the committed bytes, so what a MacBook
    # that refuses builds runs is what HEAD names (`BUILD_HOST_ADMIT`).
    subset_committed() {
        local blob work copy
        subset_why=""
        subset_run=""
        blob="$(git rev-parse --verify -q 'HEAD:.config/macos-subset' 2>/dev/null)" || { subset_why="HEAD holds no .config/macos-subset"; return 1; }
        work="$(git hash-object --no-filters -- .config/macos-subset 2>/dev/null)" || work=""
        if [[ "$work" != "$blob" ]]; then subset_why="the working .config/macos-subset differs from HEAD's"; return 1; fi
        copy="$(mktemp "${TMPDIR:-/tmp}/ae-subset.XXXXXX")" || { subset_why="no temporary file for HEAD's manifest"; return 1; }
        if ! git cat-file blob "$blob" >"$copy" 2>/dev/null || ! subset_render "$copy"; then
            rm -f "$copy"
            subset_why="HEAD's .config/macos-subset: ${subset_why:-it cannot be read}"
            return 1
        fi
        rm -f "$copy"
        subset_lane
    }
    # subset_admits <lane> <args...>: the one lane a MacBook that refuses builds runs, lane `test`
    # with exactly `-E` and the committed subset's filterset; else return 1 with $subset_why
    subset_admits() {
        subset_committed || return 1
        if [[ "$1" != test || $# != 3 || "$2" != -E || "$3" != "$subset_run" ]]; then
            subset_why="only lane test with -E and the filterset of HEAD's Mac subset is admitted"
            return 1
        fi
    }
'''

# THE RELEASE PROOF HELPERS, shared by `release-proof` and the `release` recipe that calls it.
# A refusal is one `release-proof: refused: <why>` line on stderr and exit 1. The identity is
# HEAD and its tree of a CLEAN checkout: staged, unstaged and untracked changes refuse, and so
# does any git read that fails. The destination is read from the environment and validated
# before any ssh: AE_RELEASE_HP is `host` or `user@host` and AE_RELEASE_HP_ROOT an absolute
# path without a `..` segment. Neither has a default. `local` is the human-only override.
PROOF := REPEAT_NAMES + '''
    proof_refuse() { echo "release-proof: refused: $*" >&2; exit 1; }
    # proof_identity: the clean checkout's HEAD and tree in $id_head and $id_tree, or return 1 with $proof_why
    proof_identity() {
        local status sha_re='^[0-9a-f]{40}$'
        id_head=""
        id_tree=""
        status="$(git status --porcelain=v1 --untracked-files=all 2>/dev/null)" || { proof_why="git status cannot be read"; return 1; }
        if [[ -n "$status" ]]; then proof_why="the working tree is not clean (staged, unstaged or untracked changes)"; return 1; fi
        id_head="$(git rev-parse --verify -q HEAD 2>/dev/null)" || { proof_why="git cannot read HEAD"; return 1; }
        id_tree="$(git rev-parse --verify -q 'HEAD^{tree}' 2>/dev/null)" || { proof_why="git cannot read the tree of HEAD"; return 1; }
        if [[ ! "$id_head" =~ $sha_re || ! "$id_tree" =~ $sha_re ]]; then proof_why="git named no HEAD or tree hash"; return 1; fi
    }
    # proof_same <head> <tree>: still clean and on that HEAD and tree, or return 1 with $proof_why
    proof_same() {
        proof_identity || return 1
        if [[ "$id_head" != "$1" ]]; then proof_why="HEAD moved from $1 to $id_head"; return 1; fi
        if [[ "$id_tree" != "$2" ]]; then proof_why="the tree moved from $2 to $id_tree"; return 1; fi
    }
    # proof_destination: a usable AE_RELEASE_HP and AE_RELEASE_HP_ROOT, or return 1 with $proof_why
    proof_destination() {
        local LC_ALL=C hp="${AE_RELEASE_HP:-}" root="${AE_RELEASE_HP_ROOT:-}"
        local user_re='^[A-Za-z0-9_][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9.-]*$' host_re='^[A-Za-z0-9][A-Za-z0-9.-]*$' root_re='^/[A-Za-z0-9._/-]+$'
        if [[ -z "$hp" ]]; then proof_why="AE_RELEASE_HP is unset: name the hp as host or user@host, there is no default"; return 1; fi
        if [[ "$hp" == local ]]; then return 0; fi
        if [[ ! "$hp" =~ $user_re && ! "$hp" =~ $host_re ]]; then proof_why="AE_RELEASE_HP is not host or user@host: $hp"; return 1; fi
        if [[ -z "$root" ]]; then proof_why="AE_RELEASE_HP_ROOT is unset: name the hp main checkout, there is no default"; return 1; fi
        if [[ ! "$root" =~ $root_re || "$root/" == *"/../"* ]]; then proof_why="AE_RELEASE_HP_ROOT is not an absolute path without .. segments: $root"; return 1; fi
    }
    # proof_linux_receipt <file> <origin> <writer>: the strict receipt of the Linux whole run, in
    # r_<key>, names this $head and $tree, was built from this Mac's Cargo.lock, toolchain pin and
    # rustc with the pinned nextest ($proof_nextest_pin), was written on <writer> and not on this
    # Mac, and is at most 24 h old and 300 s in the future ($age); else proof_refuse. The hp route
    # and the cluster route share it; <origin> (`hp` or `cluster`) names the route in each refusal.
    proof_linux_receipt() {
        local file="$1" origin="$2" writer="$3" key name hp_nextest
        receipt_parse "$file" || proof_refuse "the $origin receipt is $receipt_why"
        [[ "$r_tree" == "$tree" ]] || proof_refuse "the $origin receipt names tree $r_tree, not $tree"
        [[ "$r_head" == "$head" ]] || proof_refuse "the $origin receipt names HEAD $r_head, not $head"
        for key in lock_hash toolchain_pin rustc; do
            receipt_fact "$key" || proof_refuse "this Mac cannot read its $key: $receipt_why"
            name="r_$key"
            [[ "${!name}" == "$fact" ]] || proof_refuse "$key differs ($origin: ${!name}; this Mac: $fact)"
        done
        hp_nextest="${r_nextest#cargo-nextest }"
        if [[ "$hp_nextest" == "$r_nextest" || "${hp_nextest%% *}" != "$proof_nextest_pin" ]]; then
            proof_refuse "the $origin ran $r_nextest, not the pinned cargo-nextest $proof_nextest_pin"
        fi
        [[ "$r_host" == "$writer" ]] || proof_refuse "the receipt was written on $r_host, but the $origin answered as $writer"
        receipt_fact host || proof_refuse "this Mac cannot read its host name: $receipt_why"
        [[ "$r_host" != "$fact" ]] || proof_refuse "the receipt was written on this Mac ($fact), not on the $origin"
        age=$(($(date -u +%s) - $(receipt_epoch "$r_time")))
        ((age >= -300)) || proof_refuse "the $origin receipt is dated $((-age)) s in the future, beyond the 300 s of clock skew allowed"
        ((age <= 86400)) || proof_refuse "the $origin receipt is stale: $((age / 3600)) h old, the limit is 24 h"
    }
    # THE PROOF LINE a release carries in its CHANGELOG.md entry, right below the heading, and
    # in its notes. proof_line_kind <line>: whole, cluster, merge or deviation in $proof_kind (for
    # whole and cluster, the tree in $proof_line_tree), or return 1 when the line is none of the four.
    # A whole line may name tests that failed once and then passed three repeats:
    # $proof_line_repeated is yes.
    proof_line_kind() {
        local LC_ALL=C
        local whole_re='^Release proof: hp whole receipt of ([0-9a-f]{40})(; repeated 3 times after one failure: (.*))?$'
        local cluster_re='^Release proof: cluster whole receipt of ([0-9a-f]{40}), job ae-[0-9a-f]{16}-[1-3]$'
        local merge_re='^Release proof: hp merge gate on base [0-9a-f]{40}, whole receipt age (0|[1-9][0-9]{0,4})s, not selected: (0 of all|(0|[1-9][0-9]{0,8}) of (0|[1-9][0-9]{0,8}))$'
        proof_kind=""
        proof_line_tree=""
        proof_line_repeated=no
        if [[ "$1" =~ $whole_re ]]; then
            if [[ -n "${BASH_REMATCH[2]}" ]]; then proof_line_repeated=yes; fi
            proof_line_tree="${BASH_REMATCH[1]}"
            [[ "$proof_line_repeated" == no ]] || proof_repeats_ok "${BASH_REMATCH[3]}" || return 1
            proof_kind=whole
        elif [[ "$1" =~ $cluster_re ]]; then
            proof_kind=cluster
            proof_line_tree="${BASH_REMATCH[1]}"
        elif [[ "$1" =~ $merge_re ]]; then
            proof_kind=merge
        elif [[ "$1" == "Release proof: DEVIATION, whole suite on this Mac (AE_RELEASE_HP=local)" ]]; then
            proof_kind=deviation
        else
            return 1
        fi
    }
    # proof_repeats_ok <parts>: `Linux <names>`, `macOS <names>`, or both in this order joined by ` and `
    proof_repeats_ok() {
        local rest="$1"
        if [[ "$rest" == "Linux "* ]]; then
            rest="${rest#Linux }"
            repeat_names_ok "${rest%% and macOS *}" ", " || return 1
            [[ "$rest" == *" and macOS "* ]] || return 0
            rest="macOS ${rest#* and macOS }"
        fi
        [[ "$rest" == "macOS "* ]] && repeat_names_ok "${rest#macOS }" ", "
    }
    # proof_line_whole <tree> <hp repeats> <Mac repeats>: the whole line in $proof_line; the repeats
    # are `;`-joined as in the receipts, and a release always names them
    proof_line_whole() {
        local parts=""
        [[ -z "$2" ]] || parts="Linux ${2//;/, }"
        [[ -z "$3" ]] || parts="${parts:+$parts and }macOS ${3//;/, }"
        proof_line="Release proof: hp whole receipt of $1${parts:+; repeated 3 times after one failure: $parts}"
    }
    # proof_record_write: the proof line into the record= file (temp + mv), when one was named
    proof_record_write() {
        [[ -n "$record" ]] || return 0
        if ! printf '%s\n' "$proof_line" >"$record.tmp.$$" || ! mv "$record.tmp.$$" "$record"; then
            rm -f "$record.tmp.$$"
            proof_refuse "the proof line cannot be written to $record"
        fi
    }
'''

# THE CLUSTER PROOF, proof (C) of `release-proof` (docs/development.md, "Release proof"): a whole
# green `just test` that ran as one Kubernetes Job, read live from the Kubernetes API and judged by
# the proved tree's own verifier (`examples/cluster_proof.rs` over `src/l2_model/cluster_proof.rs`).
# `release-proof cluster=<job>:<uid>` proves with it while `CLUSTER_PROOF` is on;
# `cluster-check=<job>:<uid>` reports it as evidence only, on or off, and writes no file.
#
# The authority is release configuration the owner writes outside the repository, as for the hp.
# `cluster_pins` checks it before any call: AE_RELEASE_KUBE (the absolute path of the kube client
# file itself, outside this checkout), AE_RELEASE_KUBECONFIG (an absolute file),
# AE_RELEASE_KUBE_CONTEXT, AE_RELEASE_KUBE_SERVER (the exact https URL), AE_RELEASE_KUBE_CA_SHA256
# (SHA-256 of the context's certificate-authority-data text), AE_RELEASE_KUBE_NS (a DNS label) and
# AE_RELEASE_KUBE_PLACEMENT_SHA256 (SHA-256 of the Job template's canonical placement).
#
# Every call goes through `cluster_kube`: no inherited KUBECONFIG or proxy variable, one client,
# one file, one context, one namespace, at most 30 s. `cluster_bind` reads only the context's
# cluster fields, never a credential: the context, server and CA digest must equal the pins, and
# no CA file, insecure flag, TLS server name or proxy may be set. `cluster_fetch` stages the Job,
# the Pods its controller UID selects, the container log, the Pod and the Job again, each within
# its cap (262144 bytes of JSON, 33554432 of log): a failed call, a timeout or a cap hit refuses.
# The kubeconfig's SHA-256 is taken before the bind and after the last read, and a change refuses
# before the verifier runs. `cluster_prove` then runs the verifier (`cluster_run`, which the recipe
# defines, sized and at nice 10) and the receipt checks the hp route makes (`proof_linux_receipt`),
# with the Pod as the writer. Nothing local proves anything: the replies live in the caller's
# temporary directory, and the audit file `cluster-<tree>` that a proof writes is never read.
CLUSTER_PROOF := "off"
CLUSTER := '''
    # cluster_select <job>:<uid>: $cluster_job and $cluster_uid, or proof_refuse
    cluster_select() {
        local LC_ALL=C job_re='^ae-[0-9a-f]{16}-[1-3]$' uid_re='^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
        cluster_job="${1%%:*}"
        cluster_uid="${1#*:}"
        if [[ "$1" != *:* || ! "$cluster_job" =~ $job_re || ! "$cluster_uid" =~ $uid_re ]]; then
            proof_refuse "the cluster selection is not ae-<16 hex>-<1-3>:<lowercase UUID>: $1"
        fi
    }
    # cluster_claimed: AE_LANE_CLAIM names a lock, and this checkout's lane lock ($gate_owner, from
    # `DETACHED`) is held under that name; else return 1 with $cluster_why
    cluster_claimed() {
        local LC_ALL=C claim="${AE_LANE_CLAIM:-}" claim_re='^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$' line=""
        cluster_why=""
        if [[ ! "$claim" =~ $claim_re ]]; then cluster_why="AE_LANE_CLAIM names no lock: '$claim'"; return 1; fi
        if [[ -n "$gate_owner" && -f "$gate_owner" ]]; then IFS= read -r line <"$gate_owner" || true; fi
        if [[ -z "$line" ]]; then cluster_why="the lane is free: claim it first (just lane-lock claim $claim)"; return 1; fi
        if [[ "${line%% *}" != "$claim" ]]; then cluster_why="the lane is held by $line, not by $claim"; return 1; fi
    }
    # cluster_pins: the seven release pins are well formed and the client lies outside this
    # checkout; the timeout tool in $cluster_bound; or proof_refuse
    cluster_pins() {
        local LC_ALL=C kube="${AE_RELEASE_KUBE:-}" config="${AE_RELEASE_KUBECONFIG:-}" dir top common
        local hex_re='^[0-9a-f]{64}$' context_re='^[A-Za-z0-9._@:/+-]+$' ns_re='^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$'
        local server_re='^https://[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?(:[0-9]{1,5})?(/[A-Za-z0-9._~/-]*)?$'
        if [[ "$kube" != /* || -L "$kube" || ! -f "$kube" || ! -x "$kube" ]]; then
            proof_refuse "AE_RELEASE_KUBE is not the absolute path of an executable kube client file (a link does not count): $kube"
        fi
        dir="$(cd -P "${kube%/*}/" 2>/dev/null && pwd -P)" || proof_refuse "the directory of AE_RELEASE_KUBE cannot be resolved: $kube"
        top="$(git rev-parse --show-toplevel 2>/dev/null)" && top="$(cd -P "$top" 2>/dev/null && pwd -P)" || proof_refuse "not inside a git checkout"
        common="$(receipt_root "$(git rev-parse --git-common-dir 2>/dev/null || true)")" || proof_refuse "not inside a git checkout"
        if [[ "$dir/" == "$top/"* || "$dir/" == "$common/"* ]]; then
            proof_refuse "AE_RELEASE_KUBE lies inside this checkout: the client must not come from the tree it proves"
        fi
        if [[ "$config" != /* || ! -f "$config" || ! -r "$config" ]]; then
            proof_refuse "AE_RELEASE_KUBECONFIG is not the absolute path of a readable file: $config"
        fi
        [[ "${AE_RELEASE_KUBE_CONTEXT:-}" =~ $context_re ]] || proof_refuse "AE_RELEASE_KUBE_CONTEXT is not a plain context name: ${AE_RELEASE_KUBE_CONTEXT:-}"
        [[ "${AE_RELEASE_KUBE_SERVER:-}" =~ $server_re ]] || proof_refuse "AE_RELEASE_KUBE_SERVER is not an https://host[:port][/path] URL: ${AE_RELEASE_KUBE_SERVER:-}"
        [[ "${AE_RELEASE_KUBE_CA_SHA256:-}" =~ $hex_re ]] || proof_refuse "AE_RELEASE_KUBE_CA_SHA256 is not 64 lowercase hex digits"
        [[ "${AE_RELEASE_KUBE_NS:-}" =~ $ns_re ]] || proof_refuse "AE_RELEASE_KUBE_NS is not a DNS label: ${AE_RELEASE_KUBE_NS:-}"
        [[ "${AE_RELEASE_KUBE_PLACEMENT_SHA256:-}" =~ $hex_re ]] || proof_refuse "AE_RELEASE_KUBE_PLACEMENT_SHA256 is not 64 lowercase hex digits"
        cluster_bound="$(command -v timeout || command -v gtimeout || true)"
        [[ -n "$cluster_bound" ]] || proof_refuse "the kube calls need timeout (GNU coreutils; gtimeout on a Mac with brew coreutils)"
    }
    # cluster_kube <args...>: one call of the pinned client with the pinned file, context and
    # namespace, without an inherited KUBECONFIG or proxy variable, bounded to 30 s
    cluster_kube() {
        env -u KUBECONFIG -u HTTPS_PROXY -u HTTP_PROXY -u NO_PROXY -u https_proxy -u http_proxy -u no_proxy \
            "$cluster_bound" 30 "$AE_RELEASE_KUBE" --kubeconfig "$AE_RELEASE_KUBECONFIG" \
            --context "$AE_RELEASE_KUBE_CONTEXT" --request-timeout=20s -n "$AE_RELEASE_KUBE_NS" "$@" </dev/null
    }
    # cluster_digest <file>: its SHA-256 in $cluster_sum, or proof_refuse
    cluster_digest() {
        local LC_ALL=C hex_re='^[0-9a-f]{64}$'
        cluster_sum="$(receipt_sha "$1" 2>/dev/null | cut -d' ' -f1)" || cluster_sum=""
        [[ "$cluster_sum" =~ $hex_re ]] || proof_refuse "the SHA-256 of $1 cannot be read"
    }
    # cluster_bind: the pinned context's cluster fields, read without any credential, equal the
    # pins; or proof_refuse
    cluster_bind() {
        local LC_ALL=C out="$cluster_dir/authority" status=0 line n=0 size ca_sum
        local context="" server="" ca="" ca_file="" insecure="" tls_name="" proxy=""
        local fields='{.contexts[0].name}{"\n"}{.clusters[0].cluster.server}{"\n"}{.clusters[0].cluster.certificate-authority-data}{"\n"}{.clusters[0].cluster.certificate-authority}{"\n"}{.clusters[0].cluster.insecure-skip-tls-verify}{"\n"}{.clusters[0].cluster.tls-server-name}{"\n"}{.clusters[0].cluster.proxy-url}{"\n"}'
        cluster_kube config view --minify --raw -o "jsonpath=$fields" 2>"$cluster_dir/authority.err" | head -c 65537 >"$out" || status=$?
        ((status == 0)) || proof_refuse "the kube client cannot read the pinned context (exit $status)"
        size="$(wc -c <"$out" | tr -d ' ')"
        if ((size > 65536)) || [[ -n "$(tail -c 1 "$out" | tr -d '\n')" ]]; then
            proof_refuse "the kube client answered the context fields in no LF-ended text of at most 64 KiB"
        fi
        while IFS= read -r line; do
            n=$((n + 1))
            case "$n" in
                1) context="$line" ;;
                2) server="$line" ;;
                3) ca="$line" ;;
                4) ca_file="$line" ;;
                5) insecure="$line" ;;
                6) tls_name="$line" ;;
                7) proxy="$line" ;;
            esac
        done <"$out"
        ((n == 7)) || proof_refuse "the kube client answered $n lines for the 7 fields of the pinned context"
        [[ "$context" == "$AE_RELEASE_KUBE_CONTEXT" ]] || proof_refuse "the kubeconfig resolves context $context, not the pinned $AE_RELEASE_KUBE_CONTEXT"
        [[ "$server" == "$AE_RELEASE_KUBE_SERVER" ]] || proof_refuse "the pinned context names server $server, not the pinned $AE_RELEASE_KUBE_SERVER"
        ca_sum="$(printf '%s' "$ca" | receipt_sha | cut -d' ' -f1)" || ca_sum=""
        [[ -n "$ca" && "$ca_sum" == "$AE_RELEASE_KUBE_CA_SHA256" ]] || proof_refuse "the certificate-authority-data of the pinned context is not the pinned CA"
        [[ -z "$ca_file$insecure$tls_name$proxy" ]] || proof_refuse "the pinned context sets a CA file, insecure-skip-tls-verify, tls-server-name or proxy-url"
    }
    # cluster_get <name> <cap> <kube args...>: one reply in $cluster_dir/<name>, at most <cap>
    # bytes; or proof_refuse
    cluster_get() {
        local name="$1" cap="$2" status=0 size
        shift 2
        cluster_kube "$@" 2>"$cluster_dir/$name.err" | head -c "$((cap + 1))" >"$cluster_dir/$name" || status=$?
        if ((status != 0)); then
            head -c 2048 "$cluster_dir/$name.err" | sed 's/^/release-proof: kube: /' >&2 || true
            proof_refuse "the kube call for $name failed (exit $status)"
        fi
        size="$(wc -c <"$cluster_dir/$name" | tr -d ' ')"
        ((size <= cap)) || proof_refuse "the kube reply for $name is larger than $cap bytes"
    }
    # cluster_fetch: steps 1-5, the Job, its Pods, the log, the Pod and the Job again, in
    # $cluster_dir, and the one Pod's name in $cluster_pod; or proof_refuse
    cluster_fetch() {
        local LC_ALL=C names
        cluster_get job1 262144 get job "$cluster_job" -o json
        cluster_get pods 262144 get pods -l "batch.kubernetes.io/controller-uid=$cluster_uid" -o json
        names="$(grep -oE "\"$cluster_job-[a-z0-9]{5}\"" "$cluster_dir/pods" | sort -u)" || names=""
        if [[ -z "$names" || "$names" == *$'\n'* ]]; then
            proof_refuse "the Pods of job $cluster_job name no single Pod of that Job"
        fi
        cluster_pod="${names//\"/}"
        cluster_get log 33554432 logs "$cluster_pod" -c just --limit-bytes=33554433
        cluster_get pod2 262144 get pod "$cluster_pod" -o json
        cluster_get job2 262144 get job "$cluster_job" -o json
    }
    # cluster_facts: the verifier's fixed fact lines, in cluster_fact_<key>, for this route's Pod;
    # or proof_refuse
    cluster_facts() {
        local line key seen=""
        local want="verdict pod pod_uid image_id node_name started_at finished_at completion_time nextest doctest_ok doctest_ignored"
        while IFS= read -r line; do
            key="${line%%=*}"
            if [[ "$line" != *=* || " $want " != *" $key "* ]]; then proof_refuse "the verifier printed an unknown fact: $line"; fi
            printf -v "cluster_fact_$key" '%s' "${line#*=}"
            seen="${seen:+$seen }$key"
        done <"$cluster_dir/facts"
        [[ "$seen" == "$want" ]] || proof_refuse "the verifier printed the facts '$seen', not '$want'"
        [[ "$cluster_fact_verdict" == pass ]] || proof_refuse "the verifier's verdict is $cluster_fact_verdict"
        [[ "$cluster_fact_pod" == "$cluster_pod" ]] || proof_refuse "the verifier judged Pod $cluster_fact_pod, not the $cluster_pod this route read"
    }
    # cluster_prove: steps 0-8 for $head and $tree: the proved run's receipt in r_<key> and its
    # facts in cluster_fact_<key>; or proof_refuse
    cluster_prove() {
        cluster_pins
        cluster_digest "$AE_RELEASE_KUBE"
        cluster_client_sum="$cluster_sum"
        cluster_digest "$AE_RELEASE_KUBECONFIG"
        cluster_config_sum="$cluster_sum"
        echo "release-proof: reading cluster job $cluster_job ($cluster_uid) in namespace $AE_RELEASE_KUBE_NS"
        cluster_bind
        cluster_fetch
        cluster_digest "$AE_RELEASE_KUBECONFIG"
        [[ "$cluster_sum" == "$cluster_config_sum" ]] || proof_refuse "AE_RELEASE_KUBECONFIG changed while the cluster was read"
        echo "release-proof: judging the replies with this tree's verifier (cargo run --example cluster_proof)"
        nest cluster_run "head=$head" "tree=$tree" "job=$cluster_job" "uid=$cluster_uid" "ns=$AE_RELEASE_KUBE_NS" \
            "placement=$AE_RELEASE_KUBE_PLACEMENT_SHA256" "now=$(date -u +%s)" "job1=$cluster_dir/job1" \
            "pods=$cluster_dir/pods" "log=$cluster_dir/log" "pod2=$cluster_dir/pod2" "job2=$cluster_dir/job2" \
            "receipt=$cluster_dir/receipt" >"$cluster_dir/facts" || proof_refuse "the cluster proof verifier did not accept job $cluster_job"
        cluster_facts
        proof_linux_receipt "$cluster_dir/receipt" cluster "$cluster_pod"
    }
    # cluster_audit: the audit record .local/gate-receipts/cluster-<tree> of the main checkout
    # (temp + mv); no reader takes it as proof
    cluster_audit() {
        local root dir tmp
        root="$(receipt_root "$(git rev-parse --git-common-dir 2>/dev/null || true)")" || proof_refuse "not inside a git checkout"
        dir="$root/.local/gate-receipts"
        tmp="$dir/.cluster-$tree.tmp.$$"
        if ! mkdir -p "$dir" || ! {
            printf 'kind=cluster-proof-audit\nversion=1\n'
            printf '%s=%s\n' tree "$tree" head "$head" job "$cluster_job" uid "$cluster_uid" \
                pod "$cluster_fact_pod" pod_uid "$cluster_fact_pod_uid" image_id "$cluster_fact_image_id" \
                node_name "$cluster_fact_node_name" completion_time "$cluster_fact_completion_time" \
                nextest "$cluster_fact_nextest" doctest_ok "$cluster_fact_doctest_ok" \
                doctest_ignored "$cluster_fact_doctest_ignored" client_sha256 "$cluster_client_sum" \
                kubeconfig_sha256 "$cluster_config_sum" verified "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
        } >"$tmp" || ! mv "$tmp" "$dir/cluster-$tree"; then
            rm -f "$tmp"
            proof_refuse "the audit record cannot be written to $dir/cluster-$tree"
        fi
    }
'''

# THE MERGE-GATE PROOF, proof (B) of `release-proof` (docs/development.md, "Release proof"), tried
# only when the hp has no whole receipt for this tree. It stands in for the hp whole run when:
#
# 1. The hp has a merge-gate receipt `merge-<tree>` for exactly this clean HEAD and tree (the
#    strict fifteen-line reader, the deciding facts of this Mac, the pinned nextest, at most 24 h
#    old and 300 s in the future), and the whole receipt of this tree is positively absent.
# 2. Its merge-base M.base is on the first-parent path HEAD^ ... HEAD~63, its tree matches, and no
#    merge commit lies in M.base..HEAD.
# 3. W, the newest commit on HEAD^ ... M.base that is whole-green, is exactly M.base. A commit is
#    whole-green when the hp holds a valid whole receipt for it (strict, its tree and HEAD, its own
#    Cargo.lock and rust-toolchain.toml blobs, the merge gate's rustc and nextest, at most 24 h old),
#    or when it is a canonical release bump whose marker is absent or the whole line naming its
#    parent's tree, and its parent has such a receipt: the bump inherits that receipt and its age.
#    A receipt or a marker that names repeated tests never makes a commit whole-green here.
#    A bump whose marker is the cluster line never inherits: proof (B) stands on hp receipts only.
# 4. W..HEAD holds no merge commit and at most one `chore(release)` commit, and that one is a
#    canonical bump whose marker is not the merge-gate line. A whole or cluster marker names its
#    parent's tree.
#
# A canonical bump: one parent; subject `chore(release): v<calver>`; exactly the six version paths
# changed, five of them byte for byte as the release writes them from the parent (Cargo.toml's
# first version line, the ae package's version in Cargo.lock and fuzz/Cargo.lock, the release
# badge line of README.md and docs/index.md); its CHANGELOG.md opens with `## [v<calver>] - <date>`,
# and the line right below is its marker. A legacy entry without a marker counts as whole.
#
# The hp is asked with bounded `timeout 30 ssh` calls only: one fixed POSIX sh program reports
# `absent`, `present` or `error` for each receipt name, and each receipt it needs is read with the
# same `hostname -s; head -c 8193` form as proof (A). merge_proof never refuses: it returns 1 with
# $merge_why, and release-proof then goes on as without it.
#
# bash 3.2 safe (a Mac's /bin/bash): no associative arrays, no mapfile, no empty "${a[@]}".
MERGE_PROOF := '''
    merge_status_sh='root=$1
        shift
        l=$root/.local
        d=$l/gate-receipts
        hostname -s || exit 9
        ok=yes
        if [ -L "$l" ] || [ -L "$d" ]; then ok=no
        elif [ -e "$d" ]; then if [ -d "$d" ] && [ -r "$d" ] && [ -x "$d" ]; then :; else ok=no; fi
        elif [ -e "$l" ]; then if [ -d "$l" ] && [ -x "$l" ]; then :; else ok=no; fi
        elif [ -d "$root" ] && [ -x "$root" ]; then :
        else ok=no
        fi
        for n in "$@"; do
            f=$d/$n
            if [ "$ok" = no ] || [ -L "$f" ]; then echo "error $n"
            elif [ -f "$f" ] && [ -r "$f" ]; then echo "present $n"
            elif [ -e "$f" ]; then echo "error $n"
            else echo "absent $n"
            fi
        done'
    # merge_text_ok <file> <bytes>: non-empty, at most <bytes>, printable ASCII and LF, LF-terminated
    merge_text_ok() {
        local size stray
        size="$(wc -c <"$1" 2>/dev/null | tr -d ' ')" || return 1
        [[ -n "$size" ]] && ((size > 0 && size <= $2)) || return 1
        stray="$(env LC_ALL=C tr -d '[:print:]\n' <"$1" | wc -c | tr -d ' ')" || return 1
        [[ "$stray" == 0 && -z "$(tail -c 1 "$1")" ]]
    }
    # merge_fetch <name> <out>: one receipt, read as proof (A) reads it, the hp's first line checked.
    # Returns 2 when the hp did not hand it over, which leaves the receipt unknown, and 1 when the
    # bytes it handed over exceed 8192, which makes it invalid.
    merge_fetch() {
        local code=0 first size
        "$bound" 30 ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$AE_RELEASE_HP" \
            "hostname -s; head -c 8193 $AE_RELEASE_HP_ROOT/.local/gate-receipts/$1" \
            >"$reply_dir/m-fetch" 2>"$reply_dir/m-err" || code=$?
        if ((code != 0)); then merge_why="the hp did not hand over the receipt $1 (exit $code)"; return 2; fi
        first="$(head -n 1 "$reply_dir/m-fetch")"
        if [[ "$first" != "$merge_host" ]]; then merge_why="the hp answered as $first, before as $merge_host"; return 2; fi
        tail -n +2 "$reply_dir/m-fetch" >"$2" || { merge_why="the receipt $1 cannot be copied (tail exited $?)"; return 2; }
        size="$(env LC_ALL=C wc -c <"$2")" || { merge_why="the receipt $1 cannot be measured (wc -c exited $?)"; return 2; }
        size="${size//[[:space:]]/}"
        if [[ ! "$size" =~ ^[0-9]+$ ]]; then merge_why="the receipt $1 cannot be measured (wc -c printed '$size')"; return 2; fi
        if ((size > 8192)); then merge_why="the receipt $1 is larger than 8192 bytes"; return 1; fi
    }
    # merge_age <stamp>: its age in $merge_age_s, or return 1 with $merge_why (24 h, 300 s skew)
    merge_age() {
        local stamp
        stamp="$(receipt_epoch "$1")"
        [[ -n "$stamp" ]] || { merge_why="a receipt time is not a real instant"; return 1; }
        merge_age_s=$(($(date -u +%s) - stamp))
        if ((merge_age_s < -300)); then merge_why="a receipt is dated $((-merge_age_s)) s in the future, beyond the 300 s of clock skew allowed"; return 1; fi
        if ((merge_age_s > 86400)); then merge_why="a receipt is stale: $((merge_age_s / 3600)) h old, the limit is 24 h"; return 1; fi
    }
    # merge_whole_ok <index>: the hp whole receipt of candidate <index> is fetched and valid;
    # its age in $merge_age_s. Else 1 with $merge_why for an invalid receipt, or 2 when the hp did
    # not hand it over: an unknown receipt, which refuses (B).
    merge_whole_ok() {
        local c="${m_commits[$1]}" t="${m_trees[$1]}" file="$reply_dir/m-whole-$1" want
        merge_fetch "$t" "$file" || return $?
        if ! receipt_parse "$file"; then merge_why="the whole receipt of $c is $receipt_why"; return 1; fi
        if [[ -n "$r_repeated_tests" ]]; then merge_why="the whole receipt of $c names repeated tests, and such a run is never a whole-green base"; return 1; fi
        if [[ "$r_tree" != "$t" || "$r_head" != "$c" ]]; then merge_why="the whole receipt of tree $t names another commit or tree"; return 1; fi
        want="$(git cat-file blob "$c:Cargo.lock" 2>/dev/null | receipt_sha | cut -d' ' -f1)" || want=""
        if [[ -z "$want" || "$r_lock_hash" != "$want" ]]; then merge_why="the whole receipt of $c names another Cargo.lock"; return 1; fi
        want="$(git cat-file blob "$c:rust-toolchain.toml" 2>/dev/null | receipt_sha | cut -d' ' -f1)" || want=""
        if [[ -z "$want" || "$r_toolchain_pin" != "$want" ]]; then merge_why="the whole receipt of $c names another rust-toolchain.toml"; return 1; fi
        if [[ "$r_rustc" != "$m_rustc" || "$r_nextest" != "$m_nextest" ]]; then merge_why="the whole receipt of $c ran another rustc or nextest than the merge gate"; return 1; fi
        if [[ "$r_host" != "$merge_host" ]]; then merge_why="the whole receipt of $c was written on $r_host, but the hp answered as $merge_host"; return 1; fi
        merge_age "$r_time" || return 1
    }
    # merge_bump <commit>: 0 when <commit> is a canonical release bump, its marker kind in
    # $bump_marker (none, whole, cluster, deviation or merge) and in $bump_repeated whether it names
    # repeated tests; else return 1 with $merge_why
    merge_bump() {
        local r="$1" subject parents new old line state=pre count=0 marker="" ptree
        local calver_re='^chore\(release\): v([0-9]{4}\.([1-9]|1[0-2])\.[1-9][0-9]*)$'
        local heading_re='^## \[v([0-9]{4}\.([1-9]|1[0-2])\.[1-9][0-9]*)\] - [0-9]{4}-[0-9]{2}-[0-9]{2}$'
        local before="$reply_dir/m-before" after="$reply_dir/m-after" path old_badge new_badge
        local raw_re=$'^:([0-7]{6}) ([0-7]{6}) [0-9a-f]+ [0-9a-f]+ ([AM])\t(.+)$'
        bump_marker=""
        bump_repeated=no
        subject="$(git log -1 --format=%s "$r" 2>/dev/null)" || subject=""
        if [[ ! "$subject" =~ $calver_re ]]; then merge_why="the release bump $r has no canonical subject"; return 1; fi
        new="${BASH_REMATCH[1]}"
        parents="$(git rev-list --parents -n 1 "$r" 2>/dev/null)" || parents=""
        set -- $parents
        if (($# != 2)); then merge_why="the release bump $r does not have exactly one parent"; return 1; fi
        if [[ "$(git diff --no-renames --name-only "$r^" "$r" 2>/dev/null | env LC_ALL=C sort | tr '\n' ' ')" != "CHANGELOG.md Cargo.lock Cargo.toml README.md docs/index.md fuzz/Cargo.lock " ]]; then
            merge_why="the release bump $r does not change exactly the six version paths"
            return 1
        fi
        # The blob comparisons below see bytes only: every path stays a regular 100644 file.
        git diff --no-renames --raw "$r^" "$r" >"$before" 2>/dev/null || { merge_why="git cannot list the modes of the release bump $r"; return 1; }
        while IFS= read -r line; do
            if [[ ! "$line" =~ $raw_re ]]; then merge_why="the release bump $r changes a path in a way a bump never does"; return 1; fi
            if [[ "${BASH_REMATCH[2]}" != 100644 ]] || [[ "${BASH_REMATCH[3]}" == M && "${BASH_REMATCH[1]}" != 100644 ]] ||
                [[ "${BASH_REMATCH[3]}" == A && "${BASH_REMATCH[4]}" != CHANGELOG.md ]]; then
                merge_why="the release bump $r changes the mode or kind of ${BASH_REMATCH[4]}"
                return 1
            fi
        done <"$before"
        old="$(git cat-file blob "$r^:Cargo.toml" 2>/dev/null | awk '/^version = "/ { v = $0; sub(/^version = "/, "", v); sub(/"$/, "", v); print v; exit }')" || old=""
        if [[ -z "$old" ]]; then merge_why="the parent of the release bump $r names no version"; return 1; fi
        # Cargo.toml: the first version line, as `just bump` writes it.
        if ! git cat-file blob "$r^:Cargo.toml" 2>/dev/null | awk -v version="$new" '
            !done && /^version = "/ { print "version = \"" version "\""; done = 1; next }
            { print }' >"$before" || ! git cat-file blob "$r:Cargo.toml" >"$after" 2>/dev/null || ! cmp -s "$before" "$after"; then
            merge_why="the release bump $r changes Cargo.toml beyond its version"
            return 1
        fi
        # Cargo.lock: exactly the transform of `just bump`, a copy of its awk that must stay
        # byte-identical: the version of the one source-less root `ae` package, and a refusal
        # of zero or several roots. A source-backed `ae` dependency keeps its version.
        if ! git cat-file blob "$r^:Cargo.lock" 2>/dev/null | awk -v version="$new" '
            function flush(    i, name, source, versions, replaced) {
                if (n == 0) return
                name = ""
                source = 0
                versions = 0
                for (i = 1; i <= n; i++) {
                    if (lines[i] == "name = \"ae\"") name = "ae"
                    if (lines[i] ~ /^source = /) source = 1
                    if (lines[i] ~ /^version = "/) versions++
                }
                if (name == "ae" && !source) {
                    roots++
                    if (versions != 1) invalid = 1
                    if (roots == 1) {
                        replaced = 0
                        for (i = 1; i <= n; i++) {
                            if (!replaced && lines[i] ~ /^version = "/) {
                                print "version = \"" version "\""
                                replaced = 1
                            } else {
                                print lines[i]
                            }
                        }
                        if (!replaced) invalid = 1
                    } else {
                        for (i = 1; i <= n; i++) print lines[i]
                    }
                } else {
                    for (i = 1; i <= n; i++) print lines[i]
                }
                delete lines
                n = 0
            }
            /^\[\[package\]\]$/ {
                flush()
                lines[++n] = $0
                next
            }
            { lines[++n] = $0 }
            END {
                flush()
                if (roots != 1 || invalid) exit 1
            }' >"$before" || ! git cat-file blob "$r:Cargo.lock" >"$after" 2>/dev/null || ! cmp -s "$before" "$after"; then
            merge_why="the release bump $r changes Cargo.lock beyond the version of its one root ae package"
            return 1
        fi
        # fuzz/Cargo.lock: exactly the release's own fuzz-lock check, the ae package's version line.
        if ! git cat-file blob "$r^:fuzz/Cargo.lock" 2>/dev/null | awk -v version="$new" '
            /^\[\[package\]\]$/ { ae = 0 }
            /^name = "ae"$/ { ae = 1 }
            ae && /^version = / { $0 = "version = \"" version "\""; ae = 0 }
            { print }' >"$before" || ! git cat-file blob "$r:fuzz/Cargo.lock" >"$after" 2>/dev/null || ! cmp -s "$before" "$after"; then
            merge_why="the release bump $r changes fuzz/Cargo.lock beyond the ae version"
            return 1
        fi
        # README.md and docs/index.md: exactly the release badge line.
        old_badge="[![Release: $old](https://img.shields.io/badge/release-$old-blue.svg)](https://github.com/clemens33/ae/releases)"
        new_badge="[![Release: $new](https://img.shields.io/badge/release-$new-blue.svg)](https://github.com/clemens33/ae/releases)"
        for path in README.md docs/index.md; do
            if ! git cat-file blob "$r^:$path" 2>/dev/null | awk -v old="$old_badge" -v new="$new_badge" '
                $0 == old { $0 = new; n++ }
                { print }
                END { if (n != 1) exit 3 }' >"$before" || ! git cat-file blob "$r:$path" >"$after" 2>/dev/null || ! cmp -s "$before" "$after"; then
                merge_why="the release bump $r changes $path beyond its release badge"
                return 1
            fi
        done
        # CHANGELOG.md: its own entry first, and the marker right below the heading.
        git cat-file blob "$r:CHANGELOG.md" >"$after" 2>/dev/null || { merge_why="the CHANGELOG.md of the release bump $r cannot be read"; return 1; }
        while IFS= read -r line || [[ -n "$line" ]]; do
            case "$state" in
                pre)
                    [[ "$line" == "## ["* ]] || continue
                    if [[ ! "$line" =~ $heading_re || "${BASH_REMATCH[1]}" != "$new" ]]; then
                        merge_why="the CHANGELOG.md of the release bump $r does not open with the entry of v$new"
                        return 1
                    fi
                    state=first
                    ;;
                first)
                    [[ "$line" != "## ["* ]] || break
                    if [[ "$line" == "Release proof:"* ]]; then marker="$line"; count=1; fi
                    state=entry
                    ;;
                entry)
                    [[ "$line" != "## ["* ]] || break
                    [[ "$line" != "Release proof:"* ]] || count=$((count + 1))
                    ;;
            esac
        done <"$after"
        if [[ "$state" == pre ]]; then merge_why="the CHANGELOG.md of the release bump $r has no entry"; return 1; fi
        if [[ -z "$marker" ]]; then
            if ((count != 0)); then merge_why="the CHANGELOG.md entry of the release bump $r carries a proof line away from its heading"; return 1; fi
            bump_marker=none
            return 0
        fi
        if ((count != 1)) || ! proof_line_kind "$marker"; then
            merge_why="the CHANGELOG.md entry of the release bump $r carries a malformed proof line"
            return 1
        fi
        bump_marker="$proof_kind"
        bump_repeated="$proof_line_repeated"
        if [[ "$bump_marker" == whole || "$bump_marker" == cluster ]]; then
            ptree="$(git rev-parse --verify -q "$r^^{tree}" 2>/dev/null)" || ptree=""
            if [[ "$proof_line_tree" != "$ptree" ]]; then merge_why="the proof line of the release bump $r names another tree than its parent's"; return 1; fi
        fi
    }
    merge_proof() {
        local names=() states=() line c t i n k j code size w="" w_age="" a_name m_name inherit
        local host_re='^[A-Za-z0-9][A-Za-z0-9.-]*$' pair_re='^([0-9a-f]{40}) ([0-9a-f]{40})$'
        local m_tree m_head m_base m_base_tree m_verdict m_selected m_not_selected m_time key name pin bumps parents subject
        m_commits=()
        m_trees=()
        merge_why=""
        # The first-parent chain HEAD^ ... HEAD~64 and its trees, from this checkout.
        if git rev-parse -q --verify 'HEAD^' >/dev/null 2>&1; then
            git log --first-parent --format='%H %T' -n 64 'HEAD^' >"$reply_dir/m-chain" 2>/dev/null || { merge_why="git cannot list the first-parent chain"; return 1; }
            while IFS= read -r line; do
                [[ "$line" =~ $pair_re ]] || { merge_why="git listed a malformed chain line"; return 1; }
                m_commits+=("${BASH_REMATCH[1]}")
                m_trees+=("${BASH_REMATCH[2]}")
            done <"$reply_dir/m-chain"
        fi
        n=${#m_commits[@]}
        a_name="$tree"
        m_name="merge-$tree"
        names=("$a_name" "$m_name")
        i=0
        while ((i < n)); do names+=("${m_trees[$i]}"); i=$((i + 1)); done
        k=${#names[@]}
        # One fixed program reports absent, present or error for every name.
        code=0
        printf '%s\n' "$merge_status_sh" |
            "$bound" 30 ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$AE_RELEASE_HP" /bin/sh -s -- "$AE_RELEASE_HP_ROOT" "${names[@]}" \
            >"$reply_dir/m-status" 2>"$reply_dir/m-err" || code=$?
        if ((code != 0)); then merge_why="the receipt status program on the hp failed (exit $code)"; return 1; fi
        merge_text_ok "$reply_dir/m-status" 16384 || { merge_why="the receipt status answer is not plain LF-terminated text of at most 16384 bytes"; return 1; }
        i=0
        while IFS= read -r line; do
            if ((i == 0)); then
                [[ "$line" =~ $host_re ]] || { merge_why="the receipt status answer names no plain host first"; return 1; }
                merge_host="$line"
            elif ((i > k)); then
                merge_why="the receipt status answer has more lines than names"
                return 1
            elif [[ "$line" == "absent ${names[$((i - 1))]}" || "$line" == "present ${names[$((i - 1))]}" || "$line" == "error ${names[$((i - 1))]}" ]]; then
                states+=("${line%% *}")
            else
                merge_why="line $((i + 1)) of the receipt status answer is not the status of ${names[$((i - 1))]}"
                return 1
            fi
            i=$((i + 1))
        done <"$reply_dir/m-status"
        if ((i != k + 1)); then merge_why="the receipt status answer has $i lines, not $((k + 1))"; return 1; fi
        receipt_fact host || { merge_why="this Mac cannot read its host name: $receipt_why"; return 1; }
        if [[ "$merge_host" == "$fact" ]]; then merge_why="the hp answered as this Mac ($fact)"; return 1; fi
        if [[ "${states[0]}" != absent ]]; then merge_why="the whole receipt of tree $tree is ${states[0]} on the hp, not absent"; return 1; fi
        if [[ "${states[1]}" != present ]]; then merge_why="the hp has no merge-gate receipt for tree $tree (${states[1]})"; return 1; fi
        # The merge-gate receipt of this tree.
        merge_fetch "$m_name" "$reply_dir/m-merge" || return 1
        merge_receipt_parse "$reply_dir/m-merge" || { merge_why="the merge-gate receipt is $receipt_why"; return 1; }
        m_tree="$r_tree" m_head="$r_head" m_base="$r_base" m_base_tree="$r_base_tree" m_verdict="$r_verdict"
        m_selected="$r_selected" m_not_selected="$r_not_selected" m_rustc="$r_rustc" m_nextest="$r_nextest" m_time="$r_time"
        if [[ "$m_tree" != "$tree" || "$m_head" != "$head" ]]; then merge_why="the merge-gate receipt names another HEAD or tree"; return 1; fi
        for key in lock_hash toolchain_pin rustc; do
            receipt_fact "$key" || { merge_why="this Mac cannot read its $key: $receipt_why"; return 1; }
            name="r_$key"
            if [[ "${!name}" != "$fact" ]]; then merge_why="$key differs (merge gate: ${!name}; this Mac: $fact)"; return 1; fi
        done
        pin="${m_nextest#cargo-nextest }"
        if [[ "$pin" == "$m_nextest" || "${pin%% *}" != "$proof_nextest_pin" ]]; then merge_why="the merge gate ran $m_nextest, not the pinned cargo-nextest $proof_nextest_pin"; return 1; fi
        if [[ "$r_host" != "$merge_host" ]]; then merge_why="the merge-gate receipt was written on $r_host, but the hp answered as $merge_host"; return 1; fi
        merge_age "$m_time" || return 1
        merge_gate_age="$merge_age_s"
        # M.base on the first-parent path, its tree, and a linear range.
        j=-1
        i=0
        while ((i < n && i < 63)); do
            if [[ "${m_commits[$i]}" == "$m_base" ]]; then j=$i; break; fi
            i=$((i + 1))
        done
        if ((j < 0)); then merge_why="the merge base $m_base is not on the first-parent path HEAD^ ... HEAD~63"; return 1; fi
        if [[ "${m_trees[$j]}" != "$m_base_tree" ]]; then merge_why="the merge base $m_base has another tree than the receipt names"; return 1; fi
        if [[ "$(git rev-list --merges --count "$m_base..HEAD" 2>/dev/null)" != 0 ]]; then merge_why="a merge commit lies between the merge base and HEAD"; return 1; fi
        # W: the newest whole-green commit on HEAD^ ... M.base, by its own receipt or as a canonical
        # bump that inherits its parent's receipt.
        # A receipt the status program could not classify, or one it reported present that the hp
        # then did not hand over, is unknown and refuses; one handed over but invalid is skipped.
        i=0
        while ((i <= j)); do
            c="${m_commits[$i]}"
            if [[ "${states[$((i + 2))]}" == error ]]; then merge_why="the hp cannot tell whether $c has a whole receipt"; return 1; fi
            if [[ "${states[$((i + 2))]}" == present ]]; then
                code=0
                merge_whole_ok "$i" || code=$?
                ((code != 2)) || return 1
                if ((code == 0)); then
                    w="$c"
                    w_age="$merge_age_s"
                    break
                fi
            fi
            inherit=no
            subject="$(git log -1 --format=%s "$c" 2>/dev/null)" || subject=""
            if ((i + 1 < n)) && [[ "$subject" == "chore(release)"* ]] && merge_bump "$c" && [[ "$bump_repeated" == no && ( "$bump_marker" == none || "$bump_marker" == whole ) ]]; then
                if [[ "${states[$((i + 3))]}" == error ]]; then merge_why="the hp cannot tell whether ${m_commits[$((i + 1))]} has a whole receipt"; return 1; fi
                if [[ "${states[$((i + 3))]}" == present ]]; then
                    code=0
                    merge_whole_ok "$((i + 1))" || code=$?
                    ((code != 2)) || return 1
                    ((code != 0)) || inherit=yes
                fi
            fi
            if [[ "$inherit" == yes ]]; then
                w="$c"
                w_age="$merge_age_s"
                break
            fi
            i=$((i + 1))
        done
        if [[ -z "$w" ]]; then merge_why="no commit from HEAD^ to the merge base $m_base is whole-green on the hp${merge_why:+ (last: $merge_why)}"; return 1; fi
        if [[ "$w" != "$m_base" ]]; then merge_why="$w is whole-green and newer than the merge base $m_base: run the merge gate with base=$w"; return 1; fi
        # W..HEAD: no merge, at most one canonical bump, and not one proved by a merge gate.
        git log --format='%H %P%x09%s' "$w..HEAD" >"$reply_dir/m-range" 2>/dev/null || { merge_why="git cannot list $w..HEAD"; return 1; }
        bumps=0
        while IFS=$'\t' read -r parents subject; do
            set -- $parents
            if (($# != 2)); then merge_why="${1:-a commit} in $w..HEAD is a merge commit or has no parent"; return 1; fi
            [[ "$subject" == "chore(release)"* ]] || continue
            bumps=$((bumps + 1))
            if ((bumps > 1)); then merge_why="more than one release bump lies between $w and HEAD"; return 1; fi
            merge_bump "$1" || return 1
            if [[ "$bump_marker" == merge ]]; then merge_why="the release bump $1 was itself proved by a merge gate"; return 1; fi
        done <"$reply_dir/m-range"
        if [[ "$m_verdict" == whole ]]; then
            merge_counts="0 of all"
        else
            merge_counts="$m_not_selected of $((m_selected + m_not_selected))"
        fi
        ((w_age >= 0)) || w_age=0
        merge_base_commit="$w"
        merge_base_age="$w_age"
        proof_line="Release proof: hp merge gate on base $w, whole receipt age ${w_age}s, not selected: $merge_counts"
    }
'''

# THE MAC BOUNDARY RECEIPT: a separate proof written only by `test-macos`.
# Both readers use the same line grammar, with a different set of keys for this receipt.
# The Mac reader takes a bounded copy into release-proof's private reply directory.
MAC_RECEIPT := '''
    mac_boundary_keys=(host os arch tmux subset_hash toolchain_pin)
    mac_receipt_path() {
        local common root
        if ! common="$(git rev-parse --git-common-dir 2>/dev/null)" || ! root="$(receipt_root "$common")"; then
            receipt_why="cannot find the main checkout"
            return 1
        fi
        mac_receipt_file="$root/.local/gate-receipts/macos-$1"
        if [[ -L "$root/.local" || -L "${mac_receipt_file%/*}" || -L "$mac_receipt_file" ]]; then
            receipt_why="the Mac receipt path runs through a symbolic link"
            return 1
        fi
    }
    mac_receipt_parse() {
        local receipt_keys=(kind version tree head "${mac_boundary_keys[@]}" time)
        local counts lines size
        counts="$(env LC_ALL=C wc -lc <"$1")" || { receipt_why="unreadable"; return 1; }
        read -r lines size <<<"$counts"
        if ((size > 8192)); then receipt_why="larger than 8192 bytes"; return 1; fi
        # A version 2 receipt has two more lines, which the strict reader checks.
        if ((lines != ${#receipt_keys[@]} && lines != ${#receipt_keys[@]} + 2)); then
            receipt_why="malformed: expected ${#receipt_keys[@]} LF-terminated lines"
            return 1
        fi
        receipt_parse "$1"
    }
    mac_receipt_observe() {
        local key
        mac_facts=""
        for key in "${mac_boundary_keys[@]}"; do
            receipt_fact "$key" || return 1
            receipt_value_ok "$key" "$fact" || { receipt_why="the live $key fact is invalid for a Mac receipt ($fact)"; return 1; }
            mac_facts="$mac_facts$key=$fact"$'\n'
        done
    }
    mac_receipt_steady() {
        proof_same "$mac_start_head" "$mac_start_tree" || { receipt_why="$proof_why"; return 1; }
    }
    mac_receipt_start() {
        local state
        mac_start_facts=""
        read -r mac_start_head mac_start_tree state <<<"$1" || true
        if [[ "$state" != clean ]]; then
            receipt_why="the working tree was not known clean when the run started"
            return 1
        fi
        mac_receipt_steady && mac_receipt_observe || return 1
        mac_start_facts="$mac_facts"
    }
    mac_receipt_write() {
        local tmp dir version step="" status=0
        mac_receipt_steady && mac_receipt_observe || return 1
        if [[ "$mac_facts" != "$mac_start_facts" ]]; then
            receipt_why="a Mac boundary fact changed during the subset run"
            return 1
        fi
        receipt_repeats "$1" subset "$mac_start_head" "$mac_start_tree" || return 1
        mac_receipt_path "$mac_start_tree" || return 1
        dir="${mac_receipt_file%/*}"
        if ! mkdir -p "$dir" 2>/dev/null || ! tmp="$(mktemp "$dir/.tmp.macos.XXXXXX" 2>/dev/null)"; then
            receipt_why="$dir is not a writable directory"
            return 1
        fi
        # The step in progress names a failure that no earlier line explains.
        {
            step=version && receipt_fact version && version="$fact" &&
                step=repeats && receipt_repeat_lines &&
                step=time && receipt_fact time &&
                step=write && printf 'kind=macos-subset\nversion=%s\ntree=%s\nhead=%s\n%stime=%s\n%s' \
                    "$version" "$mac_start_tree" "$mac_start_head" "$mac_start_facts" "$fact" "$receipt_tail" >"$tmp" &&
                step=parse && mac_receipt_parse "$tmp" &&
                step=steady && mac_receipt_steady &&
                step=path && mac_receipt_path "$mac_start_tree" &&
                step=target && [[ ! -e "$mac_receipt_file" || -f "$mac_receipt_file" ]] &&
                step=publish && mv "$tmp" "$mac_receipt_file" &&
                step=done
        } || status=$?
        if [[ "$step" == done ]]; then
            receipt_note "wrote $mac_receipt_file"
            return 0
        fi
        rm -f "$tmp"
        receipt_why="${receipt_why:-the $step step ended with status $status}"
        return 1
    }
    mac_receipt_match() {
        local expected_head="$1" expected_tree="$2" copy="$3" key name now stamp
        local r_kind r_version r_tree r_head r_host r_os r_arch r_tmux r_subset_hash r_toolchain_pin r_time r_repeated r_repeated_tests
        local epoch_re='^(0|[1-9][0-9]{0,17})$'
        mac_receipt_path "$expected_tree" || return 1
        if [[ ! -e "$mac_receipt_file" ]]; then receipt_why="missing"; return 1; fi
        if [[ ! -f "$mac_receipt_file" ]] || ! head -c 8193 "$mac_receipt_file" >"$copy" 2>/dev/null; then
            receipt_why="unreadable"
            return 1
        fi
        mac_receipt_parse "$copy" || return 1
        if [[ "$r_tree" != "$expected_tree" ]]; then receipt_why="tree differs"; return 1; fi
        if [[ "$r_head" != "$expected_head" ]]; then receipt_why="HEAD differs"; return 1; fi
        for key in "${mac_boundary_keys[@]}"; do
            receipt_fact "$key" || return 1
            name="r_$key"
            if [[ "$fact" != "${!name}" ]]; then receipt_why="$key differs (receipt: ${!name}; now: $fact)"; return 1; fi
        done
        now="$(date -u +%s 2>/dev/null)" || now=""
        if [[ ! "$now" =~ $epoch_re ]]; then receipt_why="the local clock cannot be read"; return 1; fi
        stamp="$(receipt_epoch "$r_time")"
        mac_receipt_age=$((now - stamp))
        if ((mac_receipt_age < 0)); then receipt_why="dated in the future"; return 1; fi
        if ((mac_receipt_age > 86400)); then receipt_why="stale: $((mac_receipt_age / 3600)) h old, the limit is 24 h"; return 1; fi
        mac_repeated="$r_repeated_tests"
    }
    # A merge-gate proof and a cluster proof name no repeats, so neither takes a Mac subset that
    # needed them. `mac_receipt_file` is set only by a lookup that found the main checkout, so
    # the text names the receipt to remove only then.
    mac_repeats_ok() {
        [[ "$proof" != merge || -z "$mac_repeated" ]] ||
            proof_refuse "a merge-gate proof needs a Mac subset without repeated tests, and this one repeated ${mac_repeated//;/, }: run a whole just test on the hp for this commit, or the Mac subset again${mac_receipt_file:+ after removing $mac_receipt_file}"
        [[ "$proof" != cluster || -z "$mac_repeated" ]] ||
            proof_refuse "a cluster proof needs a Mac subset without repeated tests, and this one repeated ${mac_repeated//;/, }: run the Mac subset again${mac_receipt_file:+ after removing $mac_receipt_file}"
    }
    mac_receipt_reuse() {
        if ! mac_receipt_match "$head" "$tree" "$reply_dir/mac-receipt"; then
            echo "release-proof: no Mac boundary subset receipt matches ($receipt_why)"
            return 1
        fi
        proof_same "$head" "$tree" || proof_refuse "$proof_why while checking the Mac receipt"
        mac_repeats_ok
        echo "release-proof: using $mac_receipt_file ($mac_receipt_age s ago): skipping just test-macos"
        mac_reused=yes
    }
'''

# THE PARALLEL RELEASE PROOF (docs/development.md, "Release proof"): `release-proof hp=run`
# when the hp has no receipt for the tree yet. The hp whole run starts while the Mac checks its
# receipt or runs the subset. The release goes on only with both proofs for this exact commit.
#
# The Mac side, hp_parallel, runs in release-proof. The hp side is four functions, which reach
# the hp as text on the stdin of `ssh <hp> bash -s` (declare -f), so the hp login shell never
# parses them:
#   hp_pre     the missing-only check: the receipt is provably absent and nothing stands in the way
#   hp_launch  starts hp_leg detached (setsid nohup) and prints its pid
#   hp_leg     claims the hp lane lock, ONLY THEN prepares the warm worktree <root>-wt/release
#              at exactly this commit, runs `timeout -k 60 3600 just test` there under
#              AE_LANE_CLAIM=<lock> (another worktree than the claim), releases the
#              lock on a normal end, and writes <root>/.local/release/<run>.exit last
#   hp_poll    prints that exit record, `running`, or `gone`
# The hp leg has no remote cancel: once started it always runs to its end. A Mac refusal (a red
# subset, three lost polls, an interrupt) only stops waiting; the leg finishes alone, and its
# receipt serves a later release of the same tree. On its own timeout or a signal the leg keeps
# the hp lock and writes <run>.suspect; the lead clears that lock after checking. The staging
# ref refs/ae-release/<head> in the hp root carries the commit there; the leg deletes it once
# it has checked the commit out, or when it ends earlier. The Mac lane lock stays with the
# caller of `just release`.
HP_LEG := '''
    hp_pre() {
        local root=$1 tree=$2 head=$3 lock=$4 g r l owner
        g="$root/.local/gate-receipts"
        r="$g/$tree"
        l="$root/.local"
        [ -d "$root" ] && [ -r "$root" ] && [ -x "$root" ] || exit 5
        if [ -L "$l" ] || [ -L "$g" ] || [ -L "$r" ]; then exit 4; fi
        if [ -e "$g" ]; then
            [ -d "$g" ] && [ -r "$g" ] && [ -x "$g" ] || exit 5
        elif [ -e "$l" ]; then
            [ -d "$l" ] && [ -r "$l" ] && [ -x "$l" ] || exit 5
        fi
        if [ -e "$r" ]; then exit 3; fi
        git -C "$root" rev-parse --git-dir >/dev/null 2>&1 || exit 6
        if git -C "$root" rev-parse -q --verify "refs/ae-release/$head" >/dev/null 2>&1; then exit 7; fi
        owner="$root/.local/locks/gate/owner"
        if [ -f "$owner" ] && [ "$(head -n 1 "$owner" | cut -d ' ' -f 1)" = "$lock" ]; then exit 8; fi
        exit 0
    }
    hp_leg() {
        local root=$1 head=$2 tree=$3 lock=$4 runid=$5
        local dir="$root/.local/release" wt="$root-wt/release" ref="refs/ae-release/$head"
        local gate=prep held=no status common
        say() { echo "$(date -u +%FT%TZ) leg $runid: $*"; }
        finish() {
            local state=released
            [ "$held" = no ] || state=held
            printf 'gate=%s run=%s head=%s tree=%s lock=%s\n' "$gate" "$runid" "$head" "$tree" "$state" >"$dir/$runid.exit.tmp" &&
                mv "$dir/$runid.exit.tmp" "$dir/$runid.exit"
        }
        suspect() {
            printf 'run=%s\nhead=%s\ntree=%s\nlock=%s\nstatus=%s\nwhy=%s\nThe hp lane lock %s stays held: the lead clears it after checking that no process of this run is left.\n' \
                "$runid" "$head" "$tree" "$lock" "$gate" "$1" "$lock" >"$dir/$runid.suspect"
        }
        drop_ref() { git -C "$root" update-ref -d "$ref" "$head" 2>/dev/null || say "note: $ref could not be deleted"; }
        unlock() { if just -f "$root/justfile" -d "$root" lane-lock release "$lock"; then held=no; fi; }
        # Whatever ends the leg, its exit record exists afterwards (written last, by finish).
        leg_exit() { [ -e "$dir/$runid.exit" ] || finish; }
        trap leg_exit EXIT
        trap 'gate=signal; suspect "a signal stopped the leg"; exit 1' INT TERM
        say "claiming the hp lane as $lock"
        if ! just -f "$root/justfile" -d "$root" lane-lock claim "$lock" 1800; then
            gate=lock
            drop_ref
            exit 1
        fi
        held=yes
        say "preparing $wt at $head"
        if [ -e "$wt" ] || [ -L "$wt" ]; then
            common="$(git -C "$wt" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
            if [ "$common" != "$(cd -P "$root" && pwd -P)/.git" ] || [ -n "$(git -C "$wt" status --porcelain --untracked-files=all 2>&1)" ]; then
                say "refused: $wt is not a clean worktree of $root"
                gate=worktree
            fi
        elif ! git -C "$root" worktree add -q --detach "$wt" "$head"; then
            gate=worktree
        fi
        if [ "$gate" = prep ]; then
            if ! git -C "$wt" checkout -q --detach "$head" ||
                [ "$(git -C "$wt" rev-parse HEAD 2>/dev/null)" != "$head" ] ||
                [ "$(git -C "$wt" rev-parse 'HEAD^{tree}' 2>/dev/null)" != "$tree" ] ||
                [ -n "$(git -C "$wt" status --porcelain --untracked-files=all 2>&1)" ]; then
                say "refused: $wt is not clean on $head and tree $tree"
                gate=worktree
            fi
        fi
        drop_ref
        if [ "$gate" != prep ]; then
            unlock
            exit 1
        fi
        gate=running
        say "running just test"
        status=0
        # The claim was taken in $root and the run is in $wt, another worktree: it names its claim (#343).
        (cd "$wt" && AE_LANE_CLAIM="$lock" exec timeout -k 60 3600 just test) || status=$?
        gate=$status
        # 124 is the leg's own timeout, 128 and above a signal (timeout reports its child's
        # signal as 128+n, and 137 is its KILL). Either way part of the run may still live, so
        # the lock stays held for the lead; only an ordinary end, green or red, releases it.
        if [ "$status" -eq 124 ] || [ "$status" -ge 128 ]; then
            say "a timeout or a signal stopped just test (exit $status): the lane lock stays held"
            suspect "a timeout or a signal stopped just test (exit $status)"
            exit 1
        fi
        say "just test ended with exit $status"
        unlock
        exit 0
    }
    hp_launch() {
        local root=$1 head=$2 tree=$3 lock=$4 runid=$5 path=$6 dir file
        dir="$root/.local/release"
        mkdir -p "$dir" || exit 6
        for file in "$dir/$runid".*; do
            [ ! -e "$file" ] || exit 9
        done
        if [ "$path" != - ]; then
            PATH="$path:$PATH"
            export PATH
        fi
        setsid nohup bash -c "$(declare -f hp_leg); hp_leg \"\$@\"" hp-leg "$root" "$head" "$tree" "$lock" "$runid" \
            </dev/null >"$dir/$runid.log" 2>&1 &
        echo "$!" >"$dir/$runid.pid"
        echo "$!"
    }
    hp_poll() {
        local dir="$1/.local/release" runid=$2 pid
        if [ -f "$dir/$runid.exit" ]; then cat "$dir/$runid.exit"; return 0; fi
        pid="$(cat "$dir/$runid.pid" 2>/dev/null || true)"
        if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then echo running; return 0; fi
        if [ -f "$dir/$runid.exit" ]; then cat "$dir/$runid.exit"; return 0; fi
        echo gone
    }
    # hp_remote <function> <args…>: one bounded `ssh <hp> bash -s`, its stdin the function's text.
    hp_remote() {
        local fn=$1
        shift
        { declare -f "$fn"; [ "$fn" != hp_launch ] || declare -f hp_leg; echo "$fn \"\$@\""; } |
            "$bound" 30 ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$AE_RELEASE_HP" bash -s -- "$@"
    }
    hp_parallel() {
        local lock="release-${head:0:12}" ref="refs/ae-release/$head" runid code dropped mac_status lost=0 line deadline path
        local exit_re='^gate=([0-9]+|prep|lock|worktree|running|signal) run=([^ ]+) head=([0-9a-f]{40}) tree=([0-9a-f]{40}) lock=(released|held)$'
        runid="${head:0:12}-$(date -u +%Y%m%dT%H%M%SZ)-$$"
        path="${AE_RELEASE_HP_PATH:-}"
        if [[ -n "$path" && ! "$path" =~ ^/[A-Za-z0-9._/-]+(:/[A-Za-z0-9._/-]+)*$ ]]; then
            proof_refuse "AE_RELEASE_HP_PATH is not a ':'-separated list of absolute directories: $path"
        fi
        echo "release-proof: the hp has no receipt for tree $tree yet: its whole run starts now (run $runid)"
        code=0
        hp_remote hp_pre "$AE_RELEASE_HP_ROOT" "$tree" "$head" "$lock" >"$reply_dir/pre" 2>"$reply_dir/err" || code=$?
        case "$code" in
            0) ;;
            3) proof_refuse "the hp has a receipt for tree $tree that cannot be read" ;;
            4) proof_refuse "the hp receipt path for tree $tree runs through a symbolic link" ;;
            5) proof_refuse "a directory on the hp receipt path under $AE_RELEASE_HP_ROOT is not a readable, searchable directory" ;;
            7) proof_refuse "the hp already has $ref: a release leg for this commit is running, or one ended without deleting it; check it, then delete the ref by hand" ;;
            8) proof_refuse "the hp lane is held by $lock: a release leg for this commit is running" ;;
            124) proof_refuse "the hp did not answer the missing-only check within 30 s" ;;
            255) proof_refuse "ssh could not reach $AE_RELEASE_HP for the missing-only check (exit 255)" ;;
            *) sed 's/^/release-proof: ssh: /' "$reply_dir/err" >&2
               proof_refuse "the missing-only check on the hp failed (exit $code)" ;;
        esac
        code=0
        GIT_SSH_COMMAND="ssh -o BatchMode=yes -o ConnectTimeout=10" "$bound" 120 \
            git push -q "ssh://$AE_RELEASE_HP$AE_RELEASE_HP_ROOT" "$head:$ref" >"$reply_dir/push" 2>&1 || code=$?
        if ((code != 0)); then
            sed 's/^/release-proof: git push: /' "$reply_dir/push" >&2
            proof_refuse "the commit could not be staged on the hp as $ref (exit $code)"
        fi
        code=0
        hp_remote hp_launch "$AE_RELEASE_HP_ROOT" "$head" "$tree" "$lock" "$runid" "${path:--}" >"$reply_dir/launch" 2>"$reply_dir/err" || code=$?
        case "$code" in
            0) echo "release-proof: the hp leg $runid runs as pid $(head -n 1 "$reply_dir/launch")" ;;
            124 | 255) proof_refuse "the hp start of run $runid got no answer (exit $code): the leg may be running; it ends alone and deletes $ref, and a new release refuses until then" ;;
            *) sed 's/^/release-proof: ssh: /' "$reply_dir/err" >&2
               dropped=0
               "$bound" 30 ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$AE_RELEASE_HP" \
                   "git -C $AE_RELEASE_HP_ROOT update-ref -d $ref $head" >/dev/null 2>&1 || dropped=$?
               ((dropped == 0)) || echo "release-proof: $ref could not be deleted on the hp (exit $dropped); delete it by hand" >&2
               proof_refuse "the hp leg did not start (exit $code)" ;;
        esac

        # On a miss the foreground subset stays interruptible. If it fails or is interrupted,
        # the hp leg runs on alone and releases its own lane.
        if ! mac_receipt_reuse; then
            echo "release-proof: running the Mac boundary subset, just test-macos, while the hp runs"
            mac_status=0
            nest just test-macos || mac_status=$?
            ((mac_status == 0)) || proof_refuse "the Mac boundary subset failed (exit $mac_status); the hp leg $runid runs on alone and releases its own lane"
            proof_same "$head" "$tree" || proof_refuse "$proof_why while the Mac subset ran"
            mac_subset_repeats
        fi
        echo "release-proof: the Mac boundary subset is proved; waiting for the hp leg $runid"

        deadline=$(($(date -u +%s) + 1800 + 3660 + 120))
        while :; do
            code=0
            hp_remote hp_poll "$AE_RELEASE_HP_ROOT" "$runid" >"$reply_dir/poll" 2>"$reply_dir/err" || code=$?
            if ((code != 0)); then
                lost=$((lost + 1))
                echo "release-proof: poll $lost of 3 of the hp leg was lost (exit $code)" >&2
                ((lost < 3)) || proof_refuse "three polls of the hp leg in a row were lost; it runs on alone and releases its own lane"
            else
                lost=0
                line="$(head -n 1 "$reply_dir/poll")"
                case "$line" in
                    running) ;;
                    gone) proof_refuse "the hp leg $runid ended without an exit record" ;;
                    *)
                        [[ "$line" =~ $exit_re ]] || proof_refuse "the hp leg $runid left an exit record this proof cannot read"
                        [[ "${BASH_REMATCH[2]}" == "$runid" ]] || proof_refuse "the exit record names run ${BASH_REMATCH[2]}, not $runid"
                        [[ "${BASH_REMATCH[3]}" == "$head" && "${BASH_REMATCH[4]}" == "$tree" ]] || proof_refuse "the exit record names another commit or tree"
                        case "${BASH_REMATCH[1]}" in
                            0) ;;
                            lock) proof_refuse "the hp lane was not free within 1800 s; nothing ran there" ;;
                            worktree) proof_refuse "the warm hp worktree is not a clean worktree of $AE_RELEASE_HP_ROOT on this commit; nothing ran there" ;;
                            124 | 12[89] | 1[3-9][0-9] | 2[0-9][0-9] | signal)
                                proof_refuse "the hp leg $runid was stopped (${BASH_REMATCH[1]}); its lane lock stays held with a suspect note for the lead" ;;
                            *) proof_refuse "the hp whole suite failed (exit ${BASH_REMATCH[1]})" ;;
                        esac
                        [[ "${BASH_REMATCH[5]}" == released ]] || proof_refuse "the hp leg ended green but kept its lane lock"
                        echo "release-proof: the hp leg $runid ended green and released its lane"
                        return 0
                        ;;
                esac
            fi
            (($(date -u +%s) < deadline)) || proof_refuse "the hp leg $runid did not end within its bound"
            sleep 30
        done
    }
'''

# Cargo runs `detached` and taplo through `nest`, so a TERM to any level ends both before the
# recipe does (#342).
# Clippy (-D warnings) + taplo lint
rust-lint: _build-host
    #!/usr/bin/env bash
    set -euo pipefail
    {{ SIZING }}
    {{ NEST }}
    {{ DETACHED }}
    {{ TIMINGS }}
    timings_begin rust-lint
    timings_trap
    size_counts
    size_say rust-lint
    detached nice -n 10 cargo clippy --locked --all-targets --all-features -- -D warnings
    nest taplo lint
    timings_done

# Sized by the one helper, then capped at four jobs (a small crate set). Cargo runs `detached`,
# as in rust-lint (#342).
# Type-check every fuzz bin with the product compiler, sharing the gate cache.
rust-fuzz-check: _build-host
    #!/usr/bin/env bash
    set -euo pipefail
    {{ SIZING }}
    {{ NEST }}
    {{ DETACHED }}
    {{ TIMINGS }}
    timings_begin rust-fuzz-check
    timings_trap
    size_counts
    size_say rust-fuzz-check
    jobs="${CARGO_BUILD_JOBS:-4}"
    plain "$jobs" && [ "$jobs" -le 4 ] || jobs=4
    timings_jobs="$jobs"
    detached nice -n 10 cargo check --locked --manifest-path fuzz/Cargo.toml --bins --target-dir "${CARGO_TARGET_DIR:-$PWD/target}" --jobs "$jobs"
    timings_done

# nextest does NOT run doctests. Doctests are KEPT — they are the executable half
# of the public docs — so they get their own invocation. Dropping that second
# line silently retires a whole lane.

# One config-free named server per test-tool invocation. Every lane that can
# execute the integration target comes through here, including the mutation
# baseline and coverage.
#
# Every test scratch root (`tests/it/scratch.rs`) and every lane directory sits
# under ONE base, AE_TEST_TMPDIR or /tmp: short, because a tmux socket beneath
# it must fit AF_UNIX's 104 bytes. The lane also points TMPDIR into itself, so
# what a test, a product child or cargo-mutants' tree copy leaves in the temp
# dir leaves with the lane. NEXTEST_TEST_THREADS is the least of the free cores
# (jobs-budget, else the CPU count), the lane ceiling `lane_threads` and an
# inherited export, lowered to `loaded_threads` when load1 is above `load_ceiling`
# at the lane start or cannot be read (never a refusal), and
# CARGO_BUILD_JOBS the least of the free cores and an inherited export (without
# jobs-budget an inherited value stands, else cargo's own default); the
# lane-specific AE_TEST_THREADS / AE_TEST_JOBS replace the rule. The three heavy
# lanes run cargo at nice 10.
_tmux-isolated lane *args:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ BUILD_HOST_ADMIT }}
    {{ SUBSET }}
    {{ SIZING }}
    {{ LEDGER }}
    {{ REPEAT }}
    {{ TIMINGS }}
    lane="$1"
    shift
    # The name of the lane says whether failed tests are repeated (`REPEAT`): `test` without arguments
    # and `test-subset`. `test-once` is the bare lane without repeats, for the merge gate.
    repeats=no
    case "$lane:$#" in
        test:0) repeats=whole ;;
        test-subset:2) lane=test repeats=subset ;;
        test-once:0) lane=test ;;
    esac
    repeat_record="{{ REPEAT_CALLER }}"
    # No test inherits the id of this run, and no lane a retry: nextest reads both variables, and a
    # test that passes on a retry would be a green run that says nothing about its first failure.
    unset AE_REPEAT_RUN NEXTEST_RETRIES NEXTEST_FLAKY_RESULT
    repeat_begin="{{ RUN_START }}"
    # A MacBook that refuses builds runs only the Mac subset HEAD commits (`BUILD_HOST_ADMIT`), checked
    # after the lane name is resolved, so `test-subset` is judged as lane `test`.
    if [[ "$build_host_marked" == yes ]]; then
        subset_admits "$lane" "$@" || build_host_refuse "_tmux-isolated on this MacBook runs only the Mac subset HEAD commits: $subset_why"
    fi
    # The stress lane (just rust-stress) refuses FIRST, before any scratch, server
    # or reap exists: a named filterset, a plain repeat count and time bound, a
    # timeout tool, and a quiet machine (load1 at or below `load_ceiling`, the same
    # start ceiling a gate caps its threads at). A load it cannot read refuses too.
    if [[ "$lane" == stress ]]; then
        if (($# != 3)); then
            echo "usage: just rust-stress <nextest filterset> [count] [seconds]" >&2
            exit 2
        fi
        stress_filter="$1"
        stress_count="$2"
        stress_secs="$3"
        if [[ -z "${stress_filter//[[:space:]]/}" || "$stress_filter" == "all()" ]]; then
            echo "Error: rust-stress repeats one named filterset (a module or a test), not the suite: '$stress_filter'" >&2
            exit 2
        fi
        [[ "$stress_count" =~ ^[1-9][0-9]{0,2}$ ]] || { echo "Error: rust-stress count must be a positive integer of at most three digits, got: $stress_count" >&2; exit 2; }
        [[ "$stress_secs" =~ ^[1-9][0-9]{0,4}$ ]] || { echo "Error: rust-stress seconds must be a positive integer of at most five digits, got: $stress_secs" >&2; exit 2; }
        stress_timeout="$(command -v timeout || command -v gtimeout || true)"
        [[ -n "$stress_timeout" ]] || { echo "Error: rust-stress needs timeout (GNU coreutils; gtimeout on a Mac with brew coreutils): the time bound is not optional" >&2; exit 2; }
        load1="$(load1_now)"
        if [[ -z "$load1" ]]; then
            echo "rust-stress: refused: load1 cannot be read from uptime; a start needs load1 at or below $load_ceiling" >&2
            exit 1
        fi
        if load_above "$load1"; then
            echo "rust-stress: refused: load1 $load1 is above $load_ceiling; start when the machine is quiet" >&2
            exit 1
        fi
    fi
    # The selected nextest profile is one directory name in the report path
    # (`NEXTEST_JUNIT`), and the two lanes that read it (stress and a whole test) remove
    # the old report before nextest ever judges the name: a name that could leave the
    # store refuses here, before any scratch or file.
    if [[ "$lane" == stress || "$repeats" == subset ]] || { [[ "$lane" == test ]] && (($# == 0)); }; then
        case "${NEXTEST_PROFILE:-}" in
            . | .. | */*)
                echo "Error: NEXTEST_PROFILE must be one directory name (no '/', not '.' or '..'), got: $NEXTEST_PROFILE" >&2
                exit 2
                ;;
        esac
    fi
    base="${AE_TEST_TMPDIR:-/tmp}"
    base_real="$(cd -P "$base" 2>/dev/null && pwd || printf '%s' "$base")"
    legacy="${TMPDIR:-/tmp}"
    # A process's start identity: its `ps -o lstart=` start time, keeping the ASCII
    # letters and digits, as tests/it/parity.rs::process_identity computes it. A pid
    # alone cannot prove who holds it once its owner ended and the number was reused.
    proc_identity() {
        env LC_ALL=C ps -o lstart= -p "$1" 2>/dev/null | env LC_ALL=C tr -cd 'A-Za-z0-9'
    }
    # owner_is_dead PID [RECORDED_IDENTITY]. Dead when the pid names no process, or
    # when its identity was recorded at registration and the process now holding the
    # pid has a different, readable one (the pid was reused). Fail-safe: an owner
    # with no recorded identity, or one that cannot be read now, is ALIVE, so a
    # live owner's root is never reaped on a guess.
    # Every `return` in these helpers names its status. The cleanup trap calls them,
    # and a bare `return` inside a trap's call returned the status the shell had
    # BEFORE the trap on the pinned Debian image (measured in a Linux container: the lane
    # ended 0, so a live owner read as dead).
    owner_is_dead() {
        local owner="$1" recorded="${2-}" error current
        if error="$(env LC_ALL=C kill -0 "$owner" 2>&1)" || [[ "$error" != *"No such process"* ]]; then
            [[ -n "$recorded" ]] || return 1
            current="$(proc_identity "$owner" || true)"
            if [[ -n "$current" && "$current" != "$recorded" ]]; then
                return 0
            fi
            return 1
        fi
        return 0
    }
    # THE BOUND of the stale-scratch sweep (`reap_dead_scratch`). `bound_run <command...>` runs a
    # command as it stands, except while the sweep has set `bound_tool` (timeout or gtimeout): then
    # it runs under `<tool> -k 1 <secs>`, <secs> the least of 10 and what is left of the sweep's
    # `sweep_deadline` (a SECONDS value), and a timeout (124, or 137 after the kill) sets
    # `bound_hit`. Outside the sweep `bound_tool` is empty, so every other caller runs unchanged.
    bound_tool=""
    bound_hit=0
    sweep_deadline=0
    bound_run() {
        local secs status=0
        if [[ -z "$bound_tool" ]]; then
            "$@" || status=$?
            return "$status"
        fi
        secs=$((sweep_deadline - SECONDS))
        if ((secs > 10)); then secs=10; fi
        if ((secs < 1)); then
            bound_hit=1
            return 124
        fi
        "$bound_tool" -k 1 "$secs" "$@" || status=$?
        bound_note "$status"
        return "$status"
    }
    # bound_note STATUS: while the sweep holds `bound_tool`, a timeout status (124, or 137 after the
    # kill) sets `bound_hit`; with no `bound_tool` it does nothing, so the flag never outlives the
    # sweep or reaches the unbounded callers. A command run inside a command substitution loses the
    # flag with its subshell, so its caller notes the status.
    bound_note() { if [[ -n "$bound_tool" ]]; then case "$1" in 124 | 137) bound_hit=1 ;; esac; fi; }
    # A socket whose server is already gone counts as reaped. An installed-shape
    # test server refuses kill-server (src/l2_model/session_tmux.rs): its guard is dropped
    # first, on this explicit socket, and the kill's exit status is never taken
    # as proof: the server must stop answering.
    reap_sockets() {
        local root="$1" socket sockets error failed=0 tries status=0
        shift
        sockets="$(bound_run find "$root" -type s -print 2>/dev/null)" || status=$?
        bound_note "$status"
        ((status == 0)) || return 1
        # The optional rest of the arguments is a guard command, run after the scan and immediately
        # before EACH effect on a socket, set-option and kill-server alike (either can take the
        # bound's seconds): the sweep passes its proof that the root is still the same dead owner's,
        # so a root replaced while the scan or the set-option ran never has its sockets touched.
        if (($# > 0)) && ! "$@"; then return 1; fi
        while IFS= read -r socket; do
            [[ -n "$socket" ]] || continue
            ((bound_hit == 0)) || return 1
            if (($# > 0)) && ! "$@"; then return 1; fi
            bound_run env -u TMUX -u TMUX_PANE tmux -S "$socket" set-option -su command-alias >/dev/null 2>&1 || true
            ((bound_hit == 0)) || return 1
            if (($# > 0)) && ! "$@"; then return 1; fi
            status=0
            error="$(bound_run tmux -S "$socket" kill-server 2>&1)" || status=$?
            bound_note "$status"
            if ((status != 0)) && [[ "$error" != *"no server running"* ]]; then failed=1; fi
            tries=20
            while bound_run env -u TMUX -u TMUX_PANE tmux -S "$socket" list-sessions >/dev/null 2>&1; do
                ((--tries)) || { failed=1; break; }
                sleep 0.1
            done
        done <<<"$sockets"
        return "$failed"
    }
    # The short start timestamp, as tests/it/scratch.rs::short_start. Each
    # field takes one base-62 digit except the year, which takes two.
    short_start() {
        local digits=0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz
        local months=JanFebMarAprMayJunJulAugSepOctNovDec month day hour minute second year i
        [[ "$1" =~ ^[A-Z][a-z]{2}([A-Z][a-z]{2})([0-9]{1,2})([0-9]{2})([0-9]{2})([0-9]{2})([0-9]{4})$ ]] || return 1
        month="${BASH_REMATCH[1]}"
        day=$((10#${BASH_REMATCH[2]}))
        hour=$((10#${BASH_REMATCH[3]}))
        minute=$((10#${BASH_REMATCH[4]}))
        second=$((10#${BASH_REMATCH[5]}))
        year=$((10#${BASH_REMATCH[6]}))
        for ((i=0; i<12; i++)); do [[ "${months:i*3:3}" != "$month" ]] || break; done
        ((i < 12 && year / 62 < 62 && day < 62 && hour < 62 && minute < 62 && second < 62)) || return 1
        owner_start="${digits:year/62:1}${digits:year%62:1}${digits:i:1}${digits:day:1}${digits:hour:1}${digits:minute:1}${digits:second:1}"
    }
    # Match tests/it/scratch.rs::registered_root. Return 0 for a plain, owned
    # namespace (left in $owned), 1 for an external fixture, 2 for a protected
    # suite namespace. Legacy PID-only scratch requires a definitely absent PID.
    owned_root() {
        local owner="$1" target="$2" prefix rest dir leaf
        for prefix in "$base" "$base_real"; do
            rest="${target#"$prefix/"}"
            [[ "$rest" != "$target" ]] || continue
            dir="${rest%%/*}"
            [[ "$dir" =~ ^(ae-it-[0-9]+|ae[0-9]+[.][A-Za-z0-9]{7})$ ]] || return 1
            leaf="${rest#*/}"
            [[ "$leaf" != "$rest" && -n "$leaf" && "$leaf" != */* && "$leaf" != . && "$leaf" != .. ]] || return 2
            [[ -d "$prefix/$dir" && ! -L "$prefix/$dir" && ! -L "$target" ]] || return 2
            [[ -d "$target" || ! -e "$target" ]] || return 2
            if [[ "$dir" == "ae-it-$owner" ]]; then
                owner_is_dead "$owner" || return 2
            else
                [[ -n "$owner_start" && "$dir" == "ae$owner.$owner_start" ]] || return 2
            fi
            owned="$prefix/$dir"
            return 0
        done
        return 1
    }
    # Reap every root a DEAD owner registered in lane $1; fails if any is left.
    reap_registry() {
        local registry="$1/.ae-parity-fixtures" owner_dir owner recorded entry scratch owned owner_start failed=0
        [[ -e "$registry" ]] || return 0
        [[ -d "$registry" && ! -L "$registry" && -r "$registry" && -x "$registry" ]] || return 1
        for owner_dir in "$registry"/*; do
            [[ -e "$owner_dir" ]] || continue
            # `<pid>` or `<pid>.<identity>`, the writer's name for an owner.
            owner="${owner_dir##*/}"
            recorded=""
            [[ "$owner" != *.* ]] || { recorded="${owner#*.}"; owner="${owner%%.*}"; }
            if [[ ! -d "$owner_dir" || ! "$owner" =~ ^[0-9]+$ || ( -n "$recorded" && ! "$recorded" =~ ^[A-Za-z0-9]+$ ) ]] || ! owner_is_dead "$owner" "$recorded"; then
                failed=1
                continue
            fi
            owner_start=""
            short_start "$recorded" || true
            for entry in "$owner_dir"/*; do
                if [[ ! -L "$entry" ]]; then
                    [[ ! -e "$entry" ]] || failed=1
                    continue
                fi
                scratch="$(readlink "$entry")" || { failed=1; continue; }
                if owned_root "$owner" "$scratch"; then
                    # A kill between a test's chmod and its restore leaves 0555
                    # dirs `rm -rf` cannot empty; repair owner rwx on dirs only,
                    # per-dir before descent (a batched chmod runs after the
                    # traversal it needed), still inside the proven root: plain
                    # `find` follows no link and `-type d` never matches one.
                    reap_sockets "$owned" && find "$owned" -type d -exec chmod u+rwx {} \; 2>/dev/null && rm -rf "$owned" 2>/dev/null || failed=1
                elif [[ $? == 1 && -e "$scratch" ]]; then
                    reap_sockets "$scratch" || failed=1
                fi
            done
        done
        return "$failed"
    }
    # The lane sweep's ONE deletion rule: a transient writer race (a test's
    # orphaned child still writing) never fails the lane — the root is NAMED and
    # kept, and the next lane start retries. Only the registry reap's 30-try
    # bound may fail the lane: a root still there after 30 s is a leak of THIS
    # lane, not a race.
    keep_or_remove() {
        bound_run rm -rf "$1" 2>/dev/null || echo "note: kept $1: could not be deleted (a writer may still hold it); the next lane start retries" >&2
    }
    reap_stale_lanes() {
        local root stale name owner
        for root in "$base" "$legacy"; do
            for stale in "$root"/ae-rust-test.*; do
                [[ -d "$stale" && ! -L "$stale" ]] || continue
                name="${stale##*/ae-rust-test.}"
                owner="${name%%.*}"
                [[ "$owner" =~ ^[0-9]+$ ]] || continue
                owner_is_dead "$owner" || continue
                reap_registry "$stale" || continue
                reap_sockets "$stale" || continue
                keep_or_remove "$stale"
            done
            [[ "$legacy" != "$base" ]] || break
        done
    }
    # A dead test's root no lane registered: `ae<pid>.<start>`, legacy `ae-it-<pid>`, and the runner's own
    # `ae-it-shadow-<pid>` and `ae-it-tmux-<pid>`, each a plain directory (never a link) of this
    # uid, and only when older than this lane and its pid is gone by `owner_is_dead`
    # (no recorded identity: a pid that still answers keeps its root): a reused pid's fresh
    # root is never taken. A test killed between a chmod and its restore leaves directories at
    # 0555 that `rm -rf` cannot empty, and the old sweep named such a root again at every lane
    # start; so a root is repaired first as `reap_registry` does (`find -type d`, never a link).
    # THE SWEEP IS BOUNDED, never a failure of the lane: the `sweep_secs` budget starts on entry and
    # is checked before every entry, live roots and foreign names included; at most `sweep_scan`
    # entries are examined and `sweep_max` roots acted on per call. Every external step runs under
    # `bound_run`, whose timeout status survives a command substitution through `bound_note`; what a
    # call leaves stays for the next lane start, and a stop says so in one note. The timeout state is
    # the sweep's own: it is reset when the sweep ends, so the unbounded reaps after it never see it.
    # A root is judged and acted on one at a time, never from a list gathered earlier: `sweep_proof`
    # is taken again, with the inode it first named, after the socket scan and before each socket
    # effect, the repair and the removal, so a pid that came back or a path that was replaced while
    # the sweep worked is left alone. A probe that fails or times out proves nothing and stops the
    # sweep. Without a timeout tool (timeout, or gtimeout from brew coreutils) it cannot be bounded:
    # at the first dead root it says so and runs no external probe.
    sweep_max=64
    sweep_scan=512
    sweep_secs=20
    # sweep_proof DIR OWNER INODE FRESHNESS: DIR is still a plain directory of this uid with that
    # inode, its owner is gone, and (FRESHNESS = fresh) it is older than this lane. The freshness
    # is read once: the sweep's own work changes the directory afterwards.
    sweep_proof() {
        local dir="$1" owner="$2" ino="$3" check="$4" now fresh status=0
        [[ -d "$dir" && ! -L "$dir" && -O "$dir" ]] || return 1
        now="$(bound_run ls -di "$dir" 2>/dev/null)" || status=$?
        bound_note "$status"
        ((status == 0)) || return 1
        [[ "${now%% *}" == "$ino" ]] || return 1
        if [[ "$check" == fresh ]]; then
            fresh="$(bound_run find "$dir" -prune -newer "$test_tmux_tmp" 2>/dev/null)" || status=$?
            bound_note "$status"
            ((status == 0)) || return 1
            [[ -z "$fresh" ]] || return 1
        fi
        owner_is_dead "$owner"
    }
    # sweep_one DIR OWNER: returns 0 when the root was dealt with or left alone, 1 to stop the sweep.
    sweep_one() {
        local dir="$1" owner="$2" ino status=0
        ino="$(bound_run ls -di "$dir" 2>/dev/null)" || status=$?
        bound_note "$status"
        if ((bound_hit)); then return 1; fi
        ((status == 0)) || return 0
        ino="${ino%% *}"
        sweep_proof "$dir" "$owner" "$ino" fresh || { if ((bound_hit)); then return 1; fi; return 0; }
        if ! reap_sockets "$dir" sweep_proof "$dir" "$owner" "$ino" kept; then
            if ((bound_hit)); then return 1; fi
            return 0
        fi
        if ((bound_hit)); then return 1; fi
        sweep_proof "$dir" "$owner" "$ino" kept || { if ((bound_hit)); then return 1; fi; return 0; }
        bound_run find "$dir" -type d -exec chmod u+rwx {} \; >/dev/null 2>&1 || true
        if ((bound_hit)); then return 1; fi
        if sweep_proof "$dir" "$owner" "$ino" kept; then keep_or_remove "$dir"; fi
        if ((bound_hit)); then return 1; fi
        return 0
    }
    reap_dead_scratch() {
        local dir name owner timer scanned=0 acted=0 why=""
        timer="$(command -v timeout || command -v gtimeout || true)"
        sweep_deadline=$((SECONDS + sweep_secs))
        bound_tool="$timer"
        bound_hit=0
        for dir in "$base"/ae-it-* "$base"/ae[0-9]*.*; do
            if ((scanned >= sweep_scan)); then why="$sweep_scan entries examined"; break; fi
            if ((SECONDS >= sweep_deadline)); then why="the ${sweep_secs} s budget"; break; fi
            scanned=$((scanned + 1))
            [[ -d "$dir" && ! -L "$dir" && -O "$dir" ]] || continue
            name="${dir##*/}"
            case "$name" in
                ae-it-shadow-*) owner="${name#ae-it-shadow-}" ;;
                ae-it-tmux-*) owner="${name#ae-it-tmux-}" ;;
                ae-it-*) owner="${name#ae-it-}" ;;
                *)
                    [[ "$name" =~ ^ae([0-9]+)[.][A-Za-z0-9]{7}$ ]] || continue
                    owner="${BASH_REMATCH[1]}"
                    ;;
            esac
            [[ "$owner" =~ ^[0-9]+$ ]] || continue
            owner_is_dead "$owner" || continue
            if [[ -z "$timer" ]]; then
                echo "note: stale scratch sweep skipped: no timeout tool (timeout, or gtimeout from brew coreutils) to bound it; the next lane start retries" >&2
                break
            fi
            if ((acted >= sweep_max)); then why="$sweep_max roots"; break; fi
            acted=$((acted + 1))
            sweep_one "$dir" "$owner" || { why="the ${sweep_secs} s budget or a step timeout"; break; }
        done
        # The timeout state belongs to the sweep: the unbounded callers after it never see it.
        bound_tool=""
        bound_hit=0
        [[ -z "$why" ]] || echo "note: stale scratch sweep stopped at $why; the next lane start continues" >&2
    }
    reap_stale_lanes
    test_tmux_tmp="$(mktemp -d "$base/ae-rust-test.$$.XXXXXX")"
    cleanup() {
        local status=$? tries=30 live=30 leaked=0 was
        bound_tool=""
        [[ -z "${watcher:-}" ]] || kill "$watcher" 2>/dev/null || true
        # Explicit socket, never a short -L: outside this directory that name is the live fleet server.
        # An installed-shape test server refuses kill-server: drop its guard first, then prove
        # the server stopped answering rather than trusting the kill's exit status.
        env -u TMUX -u TMUX_PANE tmux -S "$test_tmux_tmp/tmux-$(id -u)/ae" set-option -su command-alias >/dev/null 2>&1 || true
        env -u TMUX -u TMUX_PANE tmux -S "$test_tmux_tmp/tmux-$(id -u)/ae" kill-server >/dev/null 2>&1 || true
        until ! env -u TMUX -u TMUX_PANE tmux -S "$test_tmux_tmp/tmux-$(id -u)/ae" list-sessions >/dev/null 2>&1; do
            if ((--live == 0)); then leaked=1; break; fi
            sleep 0.1
        done
        reap_dead_scratch
        # A test's orphaned child (a real opencode) can write into its root for
        # seconds after the test; past the bound the lane fails, and the next
        # lane start retries.
        until reap_registry "$test_tmux_tmp"; do
            if ((--tries == 0)); then
                echo "error: kept $test_tmux_tmp: a registered scratch root or its tmux server outlived the lane" >&2
                repeat_stage || true
                repeat_end $((status ? status : 1)) || true
                timings_write $((status ? status : 1)) || true
                exit $((status ? status : 1))
            fi
            sleep 1
        done
        if ((leaked)); then
            echo "error: kept $test_tmux_tmp: the lane's own tmux server outlived its cleanup" >&2
            repeat_stage || true
            repeat_end $((status ? status : 1)) || true
            timings_write $((status ? status : 1)) || true
            exit $((status ? status : 1))
        fi
        ! repeat_stage || keep_or_remove "$test_tmux_tmp"
        was=$status
        repeat_end "$status" || status=$?
        timings_settle "$status" || true
        timings_write "$status" || true
        # Only a changed status is an exit of its own: after a signal $? can be 0 here.
        ((status == was)) || exit "$status"
    }
    trap cleanup EXIT
    # Cargo runs in a session of its own with no controlling terminal, so no
    # test can take the lane's terminal for a tmux pane it is in (#149). The
    # perl supervisor (REAP) stays in this shell's process group and is started
    # through `nest`, so a signal to any level reaches it and this shell waits
    # for it. It records the run in the main checkout's registry before cargo
    # starts, reaps every process of the run, and ends as cargo did (#340). The
    # registry and `detached` are the one shared text DETACHED.
    {{ NEST }}
    {{ DETACHED }}
    reap_dead_scratch
    mkdir "$test_tmux_tmp/tmp"
    export TMPDIR="$test_tmux_tmp/tmp"
    export TMUX_TMPDIR="$test_tmux_tmp"
    # In-process code reads the state root from the environment, so the lane gives
    # it an empty root of its own: no test reads the developer's real ~/.ae.
    mkdir "$test_tmux_tmp/ae-home"
    export AE_HOME="$test_tmux_tmp/ae-home"
    unset TMUX TMUX_PANE
    size_counts
    size_load "lane $lane"
    # A mutation run is memory-bounded in config (the nextest `mutants` profile:
    # two tests, a 60 s kill), and an env value beats a profile. So the lane may
    # TIGHTEN to one but never widen: anything but a plain 1 or 2 becomes 2, said
    # on stderr, because refusing would make an inherited wide count stop an
    # unattended run.
    if [[ "$lane" == mutants && ! "$NEXTEST_TEST_THREADS" =~ ^[12]$ ]]; then
        threads_from="$threads_from, was $NEXTEST_TEST_THREADS, capped"
        export NEXTEST_TEST_THREADS=2
    fi
    size_say "lane $lane"
    # An owned sentry proves every in-process fleet read stays on this run's
    # server. It is deliberately visible: Name(ae) is a real entitlement, and
    # tests asserting whole-fleet cardinality account for this one row.
    tmux -f /dev/null -L ae new-session -d -s foreign-review-sentry -e AE_SESSION=foreign-review-sentry
    # The mutation lane's memory ceiling. A mutant that turns a loop bound into
    # an unbounded allocation drives one test to ~2 GB/s, which no timeout
    # outruns and no rlimit stops on macOS, so this polls the process table
    # twice a second and SIGKILLs a TEST BINARY (first argv word under
    # target/*/deps/) that is a descendant of this lane's cargo-mutants and
    # holds more than AE_MUTANTS_RSS_MAX_MB (default 2048; an unusable value
    # is ignored). Never cargo, rustc, nextest, a linker or another lane's
    # tree. nextest then reports the test failed, so cargo-mutants will call the
    # mutant CAUGHT: every kill is therefore also appended to the receipt
    # mutants.out/ae-rss-kills.log (utc pid rss_mb binary args), which is what a
    # freeze reads to reclassify it as memory growth. `args`, not `comm`: macOS
    # prints a full path there and Linux a 15-character basename. No pid is
    # remembered past the next cycle (a recycled pid must stay bounded; a dying
    # process that still shows its rss is not logged twice), and the process is
    # re-read by pid just before the signal: a different `args` skips it. The
    # residual is a pid recycled into an identical command line inside the
    # milliseconds between that read and the kill.
    rss_watch() {
        local ceiling="${AE_MUTANTS_RSS_MAX_MB:-}" pid rss args line killed=" " now
        [[ "$ceiling" =~ ^[1-9][0-9]{0,5}$ ]] || ceiling=2048
        while sleep 0.5; do
            now=" "
            while read -r pid rss args; do
                [[ "$killed" != *" $pid "* ]] || continue
                [[ "$(ps -wwo args= -p "$pid" 2>/dev/null)" == "$args" ]] || continue
                kill -KILL "$pid" 2>/dev/null || continue
                now="$now$pid "
                line="$(date -u +%Y-%m-%dT%H:%M:%SZ) $pid $((rss / 1024)) $args"
                mkdir -p mutants.out
                echo "$line" >>mutants.out/ae-rss-kills.log
                echo "lane mutants: killed over the ${ceiling} MB ceiling: $line" >&2
            done < <(ps -axwwo pid=,ppid=,rss=,args= 2>/dev/null | awk -v root="$$" -v cap="$((ceiling * 1024))" '
                { p = $1; par[p] = $2; rss[p] = $3; exe[p] = $4; a = $0; sub(/^ *[0-9]+ +[0-9]+ +[0-9]+ +/, "", a); args[p] = a }
                function owned(p,   n, cm) {
                    for (n = 0; n < 64 && p + 0 > 1; n++) {
                        if (exe[p] ~ /(^|\/)cargo-mutants$/) cm = 1
                        if (p == root) return cm
                        p = par[p]
                    }
                    return 0
                }
                END { for (p in exe) if (exe[p] ~ /\/target\/.*\/deps\/[^\/]+$/ && rss[p] + 0 > cap && owned(p)) print p, rss[p], args[p] }')
            killed="$now"
        done
    }
    case "$lane" in
        test)
            # The timings row (`TIMINGS`) starts here. Its kind comes from the lane's own
            # arguments, and a caller label (AE_TIMINGS_KIND) may name it; neither label changes
            # which commands run. `timings_done` after the last test command marks a green run.
            timings_kind=whole
            [[ $# -eq 0 ]] || timings_kind=filtered
            case "${AE_TIMINGS_KIND:-}" in whole | subset | filtered) timings_kind="$AE_TIMINGS_KIND" ;; esac
            timings_begin "${AE_TIMINGS_RECIPE:-test}" "$timings_kind"
            # A filtered run is a receipt, not the gate: nextest only, no
            # doctests. The bare run keeps the same two commands; no "$@"
            # there (unbound under set -u on bash 3.2).
            if (( $# )); then
                [[ "$repeats" == no ]] || repeat_prepare "{{ NEXTEST_JUNIT }}"
                [[ -z "$repeat_config" ]] || set -- "$@" --config-file "$repeat_config"
                status=0
                detached cargo nextest run --locked --all-features "$@" || status=$?
                repeat_run "$status" "$@" || exit $?
                echo "note: filtered run, skipping doctests" >&2
            else
                # The ledger reads the report THIS run writes: remove the last one first.
                junit="{{ NEXTEST_JUNIT }}"
                rm -f "$junit" 2>/dev/null || { echo "note: gate ledger off: the old report $junit cannot be removed" >&2; junit=""; }
                # The ledger, the timings row and the repeats read the report of THIS run, in the scratch.
                repeat_prepare "{{ NEXTEST_JUNIT }}"
                [[ -z "$repeat_config" || -z "$junit" ]] || junit="$repeat_dir/first.xml"
                status=0
                detached nice -n 10 cargo nextest run --locked --all-features ${repeat_config:+--config-file "$repeat_config"} || status=$?
                repeat_run "$status" || exit $?
                detached nice -n 10 cargo test --doc --locked --all-features -- --test-threads "$NEXTEST_TEST_THREADS"
                ledger_report "$junit" "$NEXTEST_TEST_THREADS" || echo "note: gate ledger skipped" >&2
                timings_count "$junit"
            fi
            [[ "$repeats" == no ]] || repeat_ready=yes
            timings_done
            ;;
        cov) detached nice -n 10 cargo llvm-cov nextest --locked --all-features ;;
        mutants)
            if [[ "$test_tmux_tmp" == *"{"* || "$test_tmux_tmp" == *"}"* ]]; then
                echo "Error: mutants scratch path cannot contain braces: $test_tmux_tmp" >&2
                exit 1
            fi
            # Both artifact roots leave with the lane, including Cargo's target alias.
            export CARGO_TARGET_DIR="$test_tmux_tmp/target"
            export CARGO_BUILD_TARGET_DIR="$CARGO_TARGET_DIR"
            export CARGO_BUILD_BUILD_DIR="$CARGO_TARGET_DIR"
            rss_watch &
            watcher=$!
            status=0
            detached nice -n 10 cargo mutants --cargo-arg=--locked --jobs 1 "$@" || status=$?
            kill "$watcher" 2>/dev/null || true
            exit "$status"
            ;;
        stress)
            # ONE named filterset repeated count times (checked above, before any
            # state): nextest's own --stress-count, never a synthetic CPU burner.
            # Threads come from the sizing above (the least of the live budget, the
            # lane ceiling and an inherited export); nice 10; the time bound ends
            # the whole group (status 124) and the trap reaps the scratch.
            # nextest 0.9.143 exits 0 when only the LAST iteration passed, whatever
            # the earlier ones did (fixed upstream in 0.9.148, issue 327), so its
            # exit status alone is no verdict. The default profile's JUnit report
            # (.config/nextest.toml) holds one <testsuite name="<binary>@stress-N">
            # per binary and iteration; the lane deletes the old report first and
            # judges the fresh one after a zero exit: every iteration must be
            # there with tests in it, none may carry a failure, an error or a
            # retry that only passed, and a report that is missing, a symlink or
            # cut short fails the run (status 1). A failed iteration exits 100,
            # nextest's own failed-run status, and names the iterations as
            # nextest's log counts them (1-based). A non-zero nextest or timeout
            # status is the lane's status, never softened.
            stress_verdict() {
                local junit="$1" want="$2" said code=0
                if [[ ! -f "$junit" || -L "$junit" ]]; then
                    echo "rust-stress: FAILED: nextest exited 0 but left no JUnit report at $junit, so no iteration is proven to have passed" >&2
                    return 1
                fi
                said="$(awk -v want="$want" '
                    function join(list, sep, item) { return list == "" ? item : list sep item }
                    function attr(line, key,   v) {
                        if (!match(line, " " key "=\"[0-9]+\"")) return -1
                        v = substr(line, RSTART + length(key) + 3, RLENGTH - length(key) - 4)
                        return v + 0
                    }
                    /^[[:space:]]*<testsuite name="[^"]*@stress-[0-9]+" / {
                        match($0, /@stress-[0-9]+"/)
                        n = substr($0, RSTART + 8, RLENGTH - 9) + 0
                        t = attr($0, "tests"); e = attr($0, "errors"); f = attr($0, "failures")
                        if (t < 0 || e < 0 || f < 0) { garbled = 1; next }
                        cur = n; seen[n] = 1; tests[n] += t; bad[n] += e + f
                        next
                    }
                    /<flaky(Failure|Error)/ { if (cur != "") bad[cur]++ }
                    /<\/testsuites>/ { closed = 1 }
                    END {
                        if (garbled || !closed) { print "the JUnit report is cut short or unreadable"; exit 1 }
                        for (i = 0; i < want; i++) {
                            if (!seen[i] || tests[i] == 0) lost = join(lost, ", ", i + 1)
                            else if (bad[i] > 0) failed = join(failed, ", ", i + 1)
                        }
                        if (failed != "") say = "iteration(s) " failed " of " want " failed although nextest exited 0"
                        if (lost != "") say = join(say, "; ", "iteration(s) " lost " of " want " did not run")
                        if (say == "") { print want " of " want " iterations passed in the JUnit report"; exit 0 }
                        print say
                        exit (failed != "" ? 100 : 1)
                    }' "$junit")" || code=$?
                if ((code == 0)); then
                    echo "rust-stress: $said" >&2
                    return 0
                fi
                echo "rust-stress: FAILED: $said (JUnit report: $junit)" >&2
                return "$code"
            }
            junit="{{ NEXTEST_JUNIT }}"
            rm -f "$junit" 2>/dev/null || true
            if [[ -e "$junit" || -L "$junit" ]]; then
                echo "rust-stress: refused: the old report $junit cannot be removed, and the verdict reads a fresh one" >&2
                exit 1
            fi
            status=0
            detached nice -n 10 "$stress_timeout" -k 5 "$stress_secs" \
                cargo nextest run --locked --all-features \
                --test-threads "$NEXTEST_TEST_THREADS" --stress-count "$stress_count" -E "$stress_filter" || status=$?
            if ((status != 0)); then
                note=""
                ((status != 124)) || note=" (the ${stress_secs} s bound ended the run before every iteration ran)"
                echo "rust-stress: FAILED: nextest exited with status $status$note" >&2
                exit "$status"
            fi
            stress_verdict "$junit" "$stress_count"
            ;;
        *) echo "Error: unknown isolated test lane '$lane'" >&2; exit 2 ;;
    esac

# Run the test suite: nextest + doctests
rust-test:
    exec just _tmux-isolated test

# ON-DEMAND live smoke of ae's adapter rows against the REAL harness binaries and
# logins (docs/development.md, "Live harness smoke"). It spends a few short model
# turns per tool, so it is NEVER a dependency of `test`, `pre`, `rust-check`,
# mutants or CI: its live tests are `#[ignore]`d and need AE_HARNESS_SMOKE=1, which
# only this recipe sets. `just harness-smoke` drives AE_HARNESS_SMOKE_TOOLS;
# `just harness-smoke control` runs the hanging-shim control, which spends nothing;
# `just harness-smoke slim` asks the real claude what a slim seat sends, against a
# stand-in of the API on this machine: no login, no model and no spend.
# `just harness-smoke slim-codex` asks the real codex the same.
harness-smoke mode="": _build-host
    #!/usr/bin/env bash
    set -euo pipefail
    case "${1:-}" in
        "") filter='test(=harness_smoke::live_harness_smoke)' ;;
        control) filter='test(=harness_smoke::live_harness_smoke_hang_control)' ;;
        slim) filter='test(=harness_smoke::slim::live_slim_smoke)' ;;
        slim-codex) filter='test(=harness_smoke::slim::live_slim_codex_smoke)' ;;
        *) echo "usage: just harness-smoke [control|slim|slim-codex]" >&2; exit 2 ;;
    esac
    # The suite's runners register their scratch under TMUX_TMPDIR, so a run needs one. It is
    # this run's own; a run killed before its Drop leaves registered roots, and this trap kills
    # their private servers and removes them, then the lane.
    base="${AE_TEST_TMPDIR:-/tmp}"
    lane="$(mktemp -d "$base/ae-hs-lane.XXXXXX")"
    cleanup() {
        local status=$? entry root tries leaked=0
        for entry in "$lane"/.ae-parity-fixtures/*/*; do
            [[ -L "$entry" ]] || continue
            root="$(readlink "$entry")"
            case "$root" in
                "$base"/ae[0-9]*.*/hs.*)
                    env -u TMUX -u TMUX_PANE tmux -S "$root/sock" set-option -su command-alias >/dev/null 2>&1 || true
                    env -u TMUX -u TMUX_PANE tmux -S "$root/sock" kill-server >/dev/null 2>&1 || true
                    # The kill's exit status is not proof: the server must stop answering
                    # before its root is deleted; a survivor keeps the root and the lane.
                    tries=20
                    while env -u TMUX -u TMUX_PANE tmux -S "$root/sock" list-sessions >/dev/null 2>&1; do
                        ((--tries)) || break
                        sleep 0.1
                    done
                    if ((tries == 0)); then
                        echo "error: kept $root: its tmux server outlived the cleanup" >&2
                        leaked=1
                    else
                        rm -rf "$root"
                    fi
                    ;;
            esac
        done
        if ((leaked)); then
            echo "error: kept $lane: a registered scratch root's tmux server outlived the cleanup" >&2
            exit $((status ? status : 1))
        fi
        rm -rf "$lane"
    }
    trap cleanup EXIT
    export TMUX_TMPDIR="$lane"
    # Lane sizing, as `_tmux-isolated` does it: an explicit CARGO_BUILD_JOBS wins untouched,
    # otherwise jobs-budget (one positive integer of at most three digits, else ignored) says
    # how many cores are free now. One smoke test runs at a time, and cargo runs niced.
    if [[ -z "${CARGO_BUILD_JOBS:-}" ]] && command -v jobs-budget >/dev/null 2>&1; then
        budget="$(jobs-budget 2>/dev/null || true)"
        if [[ "$budget" =~ ^[1-9][0-9]{0,2}$ ]]; then
            export CARGO_BUILD_JOBS="$budget"
        fi
    fi
    export NEXTEST_TEST_THREADS=1
    AE_HARNESS_SMOKE=1 nice -n 10 cargo nextest run --locked --run-ignored only --no-capture -E "binary(it) & $filter"

# ON-DEMAND browser smoke of `ae web` (docs/web.md, "Browser smoke"): headless Chrome against a
# real listener on 127.0.0.1 over a scratch state root, four cells (1440x900 and 360x740, light
# and dark), one real send. It is NEVER a dependency of `test`, `test-affected`, `pre`, the Mac
# subset, mutants or CI: the test is `#[ignore]`d and needs AE_WEB_SMOKE=1, which only this
# recipe sets. Chrome is the absolute path in AE_WEB_SMOKE_CHROME, else this OS's stock install
# path, never a PATH lookup. Screenshots and the log land in .local/web-smoke/<UTC stamp>/.
# `just web-smoke plant` serves app.mjs without the topic row's focus guard and passes only
# when the run fails at focus-kept and at no other check; `just web-smoke plant-walk` serves the
# walk's Keep sending the Ask line and passes only when the run fails at walk-keep;
# `just web-smoke plant-pick` serves the recommended option without its send action and
# passes only when the run fails at t1-pick-recommended; `just web-smoke plant-tab` serves app.mjs without
# the topic tab's focus guard and passes only when the run fails at tab-focus-kept.
# tests/it/gate.rs pins the filter, the gate variable and both run lines byte for byte: change
# them together.
web-smoke mode="":
    #!/usr/bin/env bash
    set -euo pipefail
    case "${1:-}" in
        "") plant="" ;;
        plant) plant=focus ;;
        plant-walk) plant=walk ;;
        plant-pick) plant=pick ;;
        plant-tab) plant=tab ;;
        *) echo "usage: just web-smoke [plant|plant-walk|plant-pick|plant-tab]" >&2; exit 2 ;;
    esac
    chrome="${AE_WEB_SMOKE_CHROME:-}"
    if [[ -z "$chrome" ]]; then
        case "$(uname -s)" in
            Darwin) chrome="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ;;
            Linux) chrome=/usr/bin/google-chrome ;;
        esac
    fi
    if [[ "$chrome" != /* || ! -f "$chrome" || ! -x "$chrome" ]]; then
        echo "web-smoke: no Chrome at '$chrome'; set AE_WEB_SMOKE_CHROME to its absolute path" >&2
        exit 2
    fi
    out="$PWD/.local/web-smoke/$(date -u +%Y%m%dT%H%M%SZ)${plant:+-plant}"
    mkdir -p "$out"
    filter='binary(it) & test(=deliver::web_smoke::live_web_smoke)'
    export AE_WEB_SMOKE=1 AE_WEB_SMOKE_CHROME="$chrome" AE_WEB_SMOKE_OUT="$out"
    if [[ -z "$plant" ]]; then
        nice -n 10 just _tmux-isolated test --run-ignored only --no-capture -E "$filter" 2>&1 | tee "$out/run.log"
        echo "web-smoke: PASS; evidence in $out"
        exit 0
    fi
    status=0
    AE_WEB_SMOKE_PLANT="$plant" nice -n 10 just _tmux-isolated test --run-ignored only --no-capture -E "$filter" >"$out/run.log" 2>&1 || status=$?
    cat "$out/run.log"
    # The plant passes only when the run failed, said the fault was served, and every failure it
    # reports is the one check its fault must break: the focus check of the first cell, or the
    # walk's Keep check of the one cell that sends, the recommended option's send check of the topic tab cases,
    # or the tab focus check of the topic tab cases.
    case "$plant" in
        focus) check='focus-kept (1440x900 light)' ;;
        walk) check='walk-keep (1440x900 dark)' ;;
        pick) check='t1-pick-recommended (1440x900 dark)' ;;
        tab) check='tab-focus-kept (1440x900 dark)' ;;
    esac
    caught="web-smoke FAILED at $check: "
    if ((status != 0)) \
        && grep -qF 'web-smoke plant: /assets/app.mjs served without' "$out/run.log" \
        && grep -qF "$caught" "$out/run.log" \
        && ! grep -F 'web-smoke FAILED at ' "$out/run.log" | grep -qvF "$caught"; then
        echo "web-smoke plant: caught at $check, as planted (run exit $status); evidence in $out"
        exit 0
    fi
    echo "web-smoke plant: the planted fault was NOT caught at $check (run exit $status); evidence in $out" >&2
    exit 1

# Coverage is a REPORT, not a gate. It becomes a gate the day a threshold is
# ratified, and not before.

# Coverage report (not a gate)
rust-cov:
    exec just _tmux-isolated cov

# The lane that asks whether the tests DISCRIMINATE, not just whether they pass.
# Agents write tests that pass; this is the check that costs them something.

# Mutation testing
rust-mutants *args:
    #!/bin/sh
    tool=mutants
    diff=no
    filtered=no
    # Cargo-mutants passes the arguments after the first -- to nextest.
    for arg; do
        case "$tool:$arg" in
            mutants:--in-diff|mutants:--in-diff=*|mutants:-D|mutants:-D?*) diff=yes ;;
            mutants:--list|mutants:--list-files|mutants:--check) diff=no; break ;;
            mutants:--) tool=nextest ;;
            nextest:-E|nextest:-E?*|nextest:--filterset|nextest:--filterset=*|nextest:--filter-expr|nextest:--filter-expr=*)
                filtered=yes
                break
                ;;
            nextest:--) break ;;
        esac
    done
    if [ "$diff" = yes ] && [ "$filtered" = no ]; then
        printf '%s\n' "rust-mutants: warning: --in-diff can run the whole test suite. Scope the tests with -- -E '<filter>'." >&2
    fi
    exec just _tmux-isolated mutants "$@"

# The BOUNDED repeat run for a flake hunt: nextest --stress-count over ONE named
# filterset (a module or a test, never the suite) through the isolated lane.
# Threads come from the lane's sizing (the least of jobs-budget, the lane ceiling
# and an inherited export), cargo runs at nice 10 under timeout -k 5 <secs>
# (status 124 when the bound ends it), it refuses to start above load1 14, and the
# lane reaps what it started. nextest 0.9.143 exits 0 when only the last iteration
# passed, so the lane also judges the run's JUnit report and fails (status 100)
# when any iteration failed, or (status 1) when one did not run or the report is
# missing (issue 327). Synthetic CPU burners are not committed
# (docs/development.md, Stress runs). Never reached by test, pre, rust-check,
# mutants or CI. Example: just rust-stress 'test(=menu::a_test)' 20 600

# Bounded flake hunt: repeat one named nextest filterset (load1 <= 14 to start)
rust-stress filter count="10" secs="900":
    just _tmux-isolated stress "$1" "$2" "$3"

# Fuzz the parsers of hostile persisted state on an exact nightly, without
# touching ae's product compiler. This lane REPORTS and is run by a human before
# such a parser cuts over; it never gates CI, which carries no nightly. Details,
# seed layout and the pending targets: fuzz/README.md.

# Refuse a fuzz run unless the pinned tools and a current fuzz lock are here.
_fuzz-preflight:
    #!/usr/bin/env bash
    set -euo pipefail
    want="{{ CARGO_FUZZ_VERSION }}"
    have="$(cargo fuzz --version 2>/dev/null | awk '{ print $2 }' || true)"
    if [ "$have" != "$want" ]; then
        echo "Error: the fuzz lane requires cargo-fuzz $want, found ${have:-none}" >&2
        echo "       cargo install --locked --version $want cargo-fuzz" >&2
        exit 1
    fi
    if ! rustup run {{ FUZZ_TOOLCHAIN }} rustc --version >/dev/null 2>&1; then
        echo "Error: the fuzz lane requires toolchain {{ FUZZ_TOOLCHAIN }}" >&2
        echo "       rustup toolchain install {{ FUZZ_TOOLCHAIN }} --component rust-src" >&2
        exit 1
    fi
    # cargo-fuzz passes -Zbuild-std by default, which compiles std from source.
    if ! rustup component list --toolchain {{ FUZZ_TOOLCHAIN }} | grep -q "^rust-src (installed)"; then
        echo "Error: {{ FUZZ_TOOLCHAIN }} has no rust-src, and cargo-fuzz builds std from source" >&2
        echo "       rustup component add rust-src --toolchain {{ FUZZ_TOOLCHAIN }}" >&2
        exit 1
    fi
    # cargo-fuzz 0.13.2 has no --locked pass-through, so the committed lock is
    # proven HERE instead, before anything builds.
    if ! cargo +{{ FUZZ_TOOLCHAIN }} metadata --locked --manifest-path fuzz/Cargo.toml --format-version 1 >/dev/null 2>&1; then
        echo "Error: fuzz/Cargo.lock is not current — a CalVer bump moves the ae version it records" >&2
        echo "       cargo +{{ FUZZ_TOOLCHAIN }} metadata --manifest-path fuzz/Cargo.toml --format-version 1 >/dev/null" >&2
        echo "       git add fuzz/Cargo.lock" >&2
        exit 1
    fi
    # fuzz/ is not a workspace member. Check it with the PRODUCT rustfmt, as the
    # format gate does; neither check requires the fuzz nightly.
    if ! cargo fmt --manifest-path fuzz/Cargo.toml --check; then
        echo "Error: the fuzz sources are not rustfmt-clean" >&2
        echo "       cargo fmt --manifest-path fuzz/Cargo.toml" >&2
        exit 1
    fi

# Fuzz one parser (for example: just rust-fuzz target=config_parse secs=60)
rust-fuzz target secs="secs=60": _build-host _fuzz-preflight
    #!/usr/bin/env bash
    set -euo pipefail
    target="${1:-}"
    target="${target#target=}"
    secs="${2:-secs=60}"
    secs="${secs#secs=}"
    case " {{ FUZZ_TARGETS }} " in
        *" $target "*) ;;
        *) echo "Error: target must be one of: {{ FUZZ_TARGETS }}" >&2; exit 2 ;;
    esac
    # ANCHORED AND BOUNDED, because libFuzzer reads -max_total_time into an int
    # and treats zero as NO LIMIT. `00` is all-digits and is not the literal `0`,
    # so a leading-zero spelling used to pass a digits-only guard and disable the
    # bound this lane exists to impose; a value past the int range wrapped.
    # 999999s is ~11.5 days: far past any real run, far inside the range.
    if ! [[ $secs =~ ^[1-9][0-9]{0,5}$ ]]; then
        echo "Error: secs must be 1..999999 (a bounded run; 0, 00 and a leading + are not)" >&2
        exit 2
    fi
    seeds="$PWD/fuzz/seeds/$target"
    corpus="$PWD/fuzz/corpus/$target"
    if [ ! -d "$seeds" ]; then
        echo "Error: $target has no seeds directory: $seeds" >&2
        exit 2
    fi
    mkdir -p "$corpus"
    # TRACKED seeds, which is what the evidence line claims and the only part of
    # the input someone else can reproduce from the commit.
    count="$(git ls-files -- "fuzz/seeds/$target" | wc -l | tr -d '[:space:]')"
    commit="$(git rev-parse --short=8 HEAD 2>/dev/null || echo unknown)"
    if ! git diff --quiet HEAD 2>/dev/null; then
        commit="$commit-dirty"
    fi
    # The FIRST corpus path is the one libFuzzer WRITES to; the tracked seeds are
    # read alongside it. Both are absolute: the target runs from the fuzz dir.
    cargo +{{ FUZZ_TOOLCHAIN }} fuzz run "$target" "$corpus" "$seeds" -- -max_total_time="$secs"
    # The cutover evidence line. Paste it into the slice report it gates.
    echo "fuzz evidence: target=$target seeds=$count duration=${secs}s commit=$commit toolchain={{ FUZZ_TOOLCHAIN }} cargo-fuzz={{ CARGO_FUZZ_VERSION }} result=clean"

# Fuzz every hostile parser (for example: just rust-fuzz-all secs=60)
rust-fuzz-all secs="secs=60":
    #!/usr/bin/env bash
    set -euo pipefail
    secs="${1:-secs=60}"
    for target in {{ FUZZ_TARGETS }}; do
        just rust-fuzz "target=$target" "$secs"
    done

# The `--allow license-not-encountered` crutch is GONE as of the first real
# dependency (2026-08-29, P4.3 tracer A): the deny.toml allow-list is now
# minimal-to-encountered, so an unmatched entry is a genuine drift signal rather
# than the zero-dependency baseline noise it used to be. Do not re-add the flag;
# prune or extend the allow-list instead.

# Cargo runs `detached`, as every cargo step of the gate and the release does (#342, #345).
# Supply chain: advisories, licenses, bans, sources (policy in deny.toml)
rust-deny:
    #!/usr/bin/env bash
    set -euo pipefail
    {{ NEST }}
    {{ DETACHED }}
    {{ TIMINGS }}
    timings_begin rust-deny
    timings_trap
    detached cargo deny --locked check
    timings_done

# Supply-chain PROVENANCE: has a human reviewed each dependency's code? cargo-vet
# arrived with the first runtime dependency (P4.3), orthogonal to cargo-deny (do
# NOT also add cargo-audit — that duplicates deny's RustSec lane). Posture is the
# honest first setup: four trusted registries (mozilla, google, zcash, isrg) are
# imported and PINNED in supply-chain/imports.lock, so `--locked` re-checks
# offline in CI. The current graph is grandfathered as `exemptions` in
# supply-chain/config.toml — the audit BACKLOG, not an audited set: ring, rustls
# and ureq are the priority to delta-audit (their exact versions are newer than
# the registries certify), and cargo-deny already gates them for advisories. A
# dependency or version that no import covers fails HERE until it is audited or
# exemption'd — that is the point.
rust-vet:
    cargo vet --locked

# Refresh the two committed release notices after a dependency change.
licenses *args: _build-host
    #!/usr/bin/env bash
    {{ BASH_FLOOR }}
    set -euo pipefail
    {{ NEST }}
    {{ DETACHED }}
    {{ SIZING }}
    detached nice -n 10 cargo run --locked --quiet --example licenses -- "$@"

# DEV-TIME ONLY and the one recipe that fetches the model catalog (#257): regenerate
# `src/l2_model/catalog/snapshot.rs` from models.dev. No other recipe, no gate, release or CI lane
# reaches it, and no test needs the network. Everything is staged under `.local/catalog`; the
# snapshot is replaced only after the fetch, the projection and the format check all succeed.
# `input=<file>.json` regenerates from a pinned capture instead, with its response headers in
# `<file>.headers`. The header of the snapshot records the URL, the response date, the SHA-256 of
# the exact bytes and the source's licence. Review the diff like code: a rate that moves changes
# `ae usage`, and an effort list that moves changes what `ae init` offers.
catalog-refresh *args: _build-host
    #!/usr/bin/env bash
    {{ BASH_FLOOR }}
    set -euo pipefail
    {{ NEST }}
    {{ DETACHED }}
    {{ SIZING }}
    url=https://models.dev/api.json
    input=
    for arg in "$@"; do
        case "$arg" in
            input=?*.json) input="${arg#input=}" ;;
            *) echo "usage: just catalog-refresh [input=<file>.json]" >&2; exit 2 ;;
        esac
    done
    sums() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi; }
    mkdir -p .local/catalog
    stage="$(mktemp -d .local/catalog/refresh.XXXXXX)"
    trap 'status=$?; rm -rf -- "$stage" || true; exit "$status"' EXIT
    if [[ -n "$input" ]]; then
        cp -- "$input" "$stage/api.json"
        cp -- "${input%.json}.headers" "$stage/headers"
    else
        curl --proto '=https' --fail --silent --show-error --max-time 120 \
            --dump-header "$stage/headers" --output "$stage/api.json" "$url"
    fi
    date="$(tr -d '\r' <"$stage/headers" | awk 'tolower($1) == "date:" { sub(/^[^ ]* */, ""); print }')"
    [[ -n "$date" && "$date" != *$'\n'* ]] || { echo "catalog-refresh: the response names no single Date" >&2; exit 1; }
    sha="$(sums <"$stage/api.json")"
    size_counts
    detached nice -n 10 cargo run --locked --quiet --example catalog_gen -- \
        "$url" "$date" "${sha%% *}" <"$stage/api.json" >"$stage/snapshot.rs"
    rustfmt --check --edition 2024 "$stage/snapshot.rs"
    mv -- "$stage/snapshot.rs" src/l2_model/catalog/snapshot.rs
    git --no-pager diff --stat -- src/l2_model/catalog/snapshot.rs

# Reclaim THIS checkout's stale ae build output and keep the compiled dependencies.
# Every CalVer bump and source edit leaves another version's units behind
# (docs/development.md, Build disk); `cargo clean -p ae` drops the ae package's
# artifacts of every version from the six trees below, and the next gate
# rebuilds them in a minute or two. `just rust-prune` only REPORTS;
# `just rust-prune apply=yes` cleans. It judges the one tree it runs in, so run
# it from a checkout's root, once per checkout.
#
# THE GUARDS ARE THE POINT, not the six cleans. It refuses (exit 1, one line
# naming the guard) when a redirect variable is set, when `cargo metadata`
# (asked from this tree, because cargo finds `.cargo/config.toml` from the
# working directory and its parents, not from `--manifest-path`) puts the target
# or build directory anywhere but `target/`, when `target/` or a tree below it is
# a link, when any process outside this run's own ancestry has an argv or a
# working directory under the checkout, and when what `cargo clean --dry-run
# --verbose` says for a tree is not provable: every non-empty line of its STDOUT
# must be an absolute path inside the tree and link-free, and its stderr must hold
# exactly one valid `Summary` line (a genuine zero-removal run has an empty stdout
# and `Summary 0 files`).
# No `rm`, no glob: cargo does the removal, and the two guard trees are named.
# `ps` is required; `lsof` is used when installed, and without it the run says so
# and judges by argv alone. A lane between phases, with no child alive, is
# invisible to both: do not run this during a gate. Do not pipe its output
# either: the pipe's other end runs in the checkout and is refused.
rust-prune apply="":
    #!/usr/bin/env bash
    set -euo pipefail
    case "${1:-}" in
        "") mode=report ;;
        apply=yes) mode=apply ;;
        *) echo "Error: rust-prune takes no argument (a report) or apply=yes" >&2; exit 2 ;;
    esac
    refuse() { echo "rust-prune: refused: $*" >&2; exit 1; }
    for var in CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR CARGO_BUILD_BUILD_DIR CARGO_BUILD_TARGET; do
        [ -z "${!var+x}" ] || refuse "$var is set; a redirected build directory is not one this recipe judges"
    done
    top="$(git rev-parse --show-toplevel 2>/dev/null)" || refuse "not inside a git checkout"
    root="$(cd -P "$top" && pwd -P)"
    [ "$(pwd -P)" = "$root" ] || refuse "run it from the checkout root, $root"
    target="$root/target"
    if [ ! -e "$target" ] && [ ! -L "$target" ]; then
        echo "rust-prune: no target/ in $root, nothing to do"
        exit 0
    fi
    # A real directory, not a link, whose physical path is exactly $1.
    plain_dir() { [ -d "$1" ] && [ ! -L "$1" ] && [ "$(cd -P "$1" 2>/dev/null && pwd -P)" = "$1" ]; }
    plain_dir "$target" || refuse "$target is not a plain directory"
    # Refuse when a process outside THIS run's own ancestry (the recipe shell, just,
    # the invoking shell) has an argv naming the checkout or its working directory
    # inside it. Anything else, same cwd or not, is somebody else's. Without `lsof`
    # the working-directory half cannot be asked: that is said once per run.
    lsof_noted=""
    in_use() {
        local table pid ppid cmd n=0 i cur=$$ hops=0 up="" ancestry=" " out line path
        local -a pids ppids cmds
        table="$(ps -A -ww -o pid=,ppid=,command= 2>/dev/null)" || refuse "ps failed, so a running build cannot be ruled out"
        while read -r pid ppid cmd; do
            case "$pid" in '' | *[!0-9]*) continue ;; esac
            pids[n]="$pid"
            ppids[n]="$ppid"
            cmds[n]="$cmd"
            n=$((n + 1))
        done <<<"$table"
        while [ "$cur" -gt 1 ] && [ "$hops" -lt 64 ]; do
            ancestry="$ancestry$cur "
            up=""
            for ((i = 0; i < n; i++)); do
                if [ "${pids[i]}" = "$cur" ]; then
                    up="${ppids[i]}"
                    break
                fi
            done
            if [ -z "$up" ]; then
                [ "$hops" -gt 0 ] || refuse "this run is not in the process table, so its own ancestry cannot be proven"
                break
            fi
            cur="$up"
            hops=$((hops + 1))
        done
        for ((i = 0; i < n; i++)); do
            case "$ancestry" in *" ${pids[i]} "*) continue ;; esac
            case "${cmds[i]}" in *"$root/"*) refuse "pid ${pids[i]} is running under $root: ${cmds[i]}" ;; esac
        done
        if command -v lsof >/dev/null 2>&1; then
            # From `/`, because lsof lists itself and inherits this directory.
            out="$(cd / && lsof -d cwd -Fpn 2>/dev/null)" || refuse "lsof failed, so a working directory under $root cannot be ruled out"
            pid=""
            while IFS= read -r line; do
                case "$line" in
                    p*) pid="${line#p}" ;;
                    n*)
                        path="${line#n}"
                        case "$path/" in
                            "$root/"*) case "$ancestry" in *" $pid "*) ;; *) refuse "pid $pid has its working directory under $root" ;; esac ;;
                        esac
                        ;;
                esac
            done <<<"$out"
        elif [ -z "$lsof_noted" ]; then
            lsof_noted=yes
            echo "rust-prune: note: lsof is not installed, so only a process whose argv names $root is seen; one that merely has its working directory there is not" >&2
        fi
    }
    in_use
    meta="$(cargo metadata --no-deps --locked --format-version 1 --manifest-path "$root/Cargo.toml" 2>/dev/null)" || refuse "cargo metadata failed, so the build directories are unknown"
    for key in target_directory build_directory; do
        dir="$(printf '%s\n' "$meta" | sed -n 's/.*"'"$key"'":"\([^"]*\)".*/\1/p' | head -1)"
        [ -n "$dir" ] || refuse "cargo metadata names no $key"
        case "$dir" in *\\*) refuse "cargo's $key is not a plain path: $dir" ;; esac
        [ "$(cd -P "$dir" 2>/dev/null && pwd -P)" = "$target" ] || refuse "cargo's $key is $dir, not $target: a redirect in a cargo config"
    done
    # The six cleans, fixed and named; $1 is a callback taking label, tree (skipped
    # when absent), root (everything cargo may remove for it lies inside; a --target
    # clean also lists the host units under target/<profile>) and cargo flags.
    each() {
        "$1" debug "$target/debug" "$target" --profile dev
        "$1" release "$target/release" "$target" --profile release
        "$1" native-release "$target/{{ RUST_NATIVE_TARGET }}" "$target" --profile release --target {{ RUST_NATIVE_TARGET }}
        "$1" musl-release "$target/x86_64-unknown-linux-musl" "$target" --profile release --target x86_64-unknown-linux-musl
        "$1" force-warn-guard "$target/force-warn-guard" "$target/force-warn-guard" --profile dev --target-dir "$target/force-warn-guard"
        "$1" world-read-guard "$target/world-read-guard" "$target/world-read-guard" --profile dev --target-dir "$target/world-read-guard"
    }
    # One dry run with its two streams kept apart: cargo's STDOUT (the paths it would
    # remove) comes first, then a `rust-prune-end <exit status>` line, then its
    # stderr (diagnostics and the Summary). The reader splits at the LAST end line,
    # so nothing on either stream can pose as the other.
    nl=$'\n'
    dry_run() {
        local err rc=0
        {
            err="$(cargo clean --locked --manifest-path "$root/Cargo.toml" -p ae "$@" --dry-run --verbose 2>&1 1>&3)" || rc=$?
            printf 'rust-prune-end %s\n%s\n' "$rc" "$err"
        } 3>&1
    }
    # Dry-run one clean and prove what cargo says. Every non-empty stdout line is an
    # absolute path inside its root with no link on the way (dot segments refused); an
    # unreadable line is a refusal, never skipped. Stderr is diagnostics only, and
    # must hold exactly one valid Summary (`Summary <n> file[s][, <size> total]`) that
    # does not claim files while listing none; a zero-removal run has an empty stdout
    # and `Summary 0 files`.
    # DFS output repeats parents, so the last proven directory spares re-walking them.
    prove() {
        local label="$1" tree="$2" top="$3" raw paths diag rc line dir ok="" d sum="" n="" rest word summaries=0 npaths=0 valid=""
        shift 3
        { [ -e "$tree" ] || [ -L "$tree" ]; } || return 0
        plain_dir "$tree" || refuse "$tree is not a plain directory"
        raw="$(dry_run "$@")"
        raw="$nl$raw"
        case "$raw" in *"${nl}rust-prune-end "*) ;; *) refuse "cargo's dry run for $label left no end marker" ;; esac
        paths=${raw%"${nl}rust-prune-end "*}
        diag=${raw#"$paths${nl}rust-prune-end "}
        rc=${diag%%"$nl"*}
        diag=${diag#"$rc$nl"}
        [ "$rc" = 0 ] || { printf '%s\n' "$diag" >&2; refuse "cargo clean --dry-run failed for $label"; }
        while IFS= read -r line; do
            [ -n "$line" ] || continue
            npaths=$((npaths + 1))
            case "$line" in /*) ;; *) refuse "cargo's dry run for $label listed a line that is not an absolute path: $line" ;; esac
            case "$line" in "$top"/*) ;; *) refuse "cargo would remove $line, outside $top" ;; esac
            case "/$line/" in */../* | */./*) refuse "cargo would remove a path with a dot segment: $line" ;; esac
            [ ! -L "$line" ] || refuse "cargo would remove through a link: $line"
            dir="${line%/*}"
            case "$ok/" in "$dir/"*) continue ;; esac
            d="$dir"
            while [ "${#d}" -gt "${#top}" ]; do
                [ ! -L "$d" ] || refuse "cargo would remove through a link: $d"
                d="${d%/*}"
            done
            ok="$dir"
        done <<<"$paths"
        while IFS= read -r line; do
            word=${line#"${line%%[! ]*}"}
            case "$word" in
                "Summary " | "Summary") summaries=$((summaries + 1)); sum="" ;;
                "Summary "*) summaries=$((summaries + 1)); sum=${word#Summary } ;;
            esac
        done <<<"$diag"
        if [ "$summaries" = 1 ]; then
            n=${sum%% *}
            rest=${sum#"$n"}
            case "$n" in
                '' | *[!0-9]*) ;;
                *) case "$rest" in " file" | " files" | " file, "*" total" | " files, "*" total") valid=yes ;; esac ;;
            esac
        fi
        [ -n "$valid" ] || refuse "cargo's dry run for $label ended without a valid Summary line (found $summaries)"
        [ "$n" = 0 ] || [ "$npaths" -gt 0 ] || refuse "cargo's dry run for $label reports $n files but listed no path on stdout"
        if [ "$mode" = report ]; then
            echo "would clean $label: $sum"
        fi
    }
    clean_one() {
        local label="$1" tree="$2" out sum
        shift 3
        { [ -e "$tree" ] || [ -L "$tree" ]; } || return 0
        out="$(cargo clean --locked --manifest-path "$root/Cargo.toml" -p ae "$@" 2>&1)" || { printf '%s\n' "$out" >&2; refuse "cargo clean failed for $label"; }
        sum="$(printf '%s\n' "$out" | sed -n 's/^ *Removed //p' | head -1)"
        echo "cleaned $label: ${sum:-done}"
    }
    each prove
    if [ "$mode" = report ]; then
        echo "rust-prune: report only, nothing removed; just rust-prune apply=yes cleans"
        exit 0
    fi
    in_use
    each clean_one
    echo "rust-prune: done; the next gate rebuilds the ae units"

# NATIVE is a real, runnable binary and is run here to prove it.
#
# THE MUSL COMPILE-SMOKE WAS REMOVED at the first dependency (2026-08-29, P4.3
# tracer A). It used to be a free `cargo check --target {{ RUST_CROSS_TARGET }}`
# that never linked. `ring` ended that: its build script compiles C for the
# target, so a musl `cargo check` needs a musl C toolchain. This recipe stays
# NATIVE-ONLY regardless: a bare clone must build with rustup and just and
# nothing else, and requiring a cross toolchain of every clone to run a release
# smoke is the wrong trade.
#
# Where the musl target IS linked is `just bundles`, which needs the prebuilt
# Homebrew toolchain ({{ RUST_MUSL_CC }}) and says so when it is missing. Where
# it is RUN is `just rust-linux-smoke`: a macOS kernel cannot exec an ELF binary,
# so "it links and carries no PT_INTERP" is the whole of what a laptop can prove.
# {{ RUST_CROSS_TARGET }} is also deny.toml's second graph.

# Release build: native binary (the musl half is `just bundles`; its RUN proof is `just rust-linux-smoke`)
rust-build-release: _build-host
    cargo build --release --locked
    @echo "==> native binary: target/release/ae"
    @./target/release/ae --version

# ── Linux container gate (local) ─────────────────────────────────────

# THE GATE ON REAL LINUX, on this machine, NATIVE arm64. `just rust-linux` (Ubuntu
# 24.04) and `just rust-linux-26` (Ubuntu 26.04, with or without a stalling
# session bus, below) run the whole gate (`just rust-setup`, then `just test`) inside a local
# Linux container. Both are ON DEMAND: `just test`, `just pre` and `just release`
# never reach them. An amd64 gate was tried and DROPPED (under QEMU user emulation
# rust-setup cannot build cargo-nextest — aws-lc-sys's cc segfaults — and six
# more tools would compile at ~6x); the smoke below still proves the shipped
# amd64 bundle under QEMU. The checkout is bound READ-ONLY, so a run cannot
# touch the live tree, and CARGO_HOME, RUSTUP_HOME and CARGO_TARGET_DIR
# live in named volumes (`ae-linux-arm64-*`, `ae-linux26-arm64-*` for the 26.04
# lane, which never shares a cache with the 24.04 one), so the host target/ is never
# written and a warm run skips the toolchain and the seven tool builds. The
# target volume is shared by EVERY checkout, so the container rebuilds the
# `ae` package from the mounted tree before the gate (#190) while the
# dependency artifacts stay warm. The
# container runs NON-ROOT, as a user whose uid IS the invoking user's: root
# ignores mode bits, so ae's 0555/0444 and permission-refusal tests would lie.
# Every container, volume and image this recipe makes carries the
# `ae.lane=linux` label, and the volumes are caches: nothing here removes one
# (remove by name, e.g. `docker volume rm ae-linux-arm64-cargo
# ae-linux-arm64-rustup ae-linux-arm64-target`, for a cold run). The recipes
# themselves take no lock; on a shared machine the batch rule serialises test
# lanes outside them.
#
# The host records HEAD, the tree id and the count of dirty paths, and the
# container compares all three on the mounted checkout before anything runs
# (exit 3 on a mismatch): a lane run is evidence for the tree it names. A dirty
# tree is identified by HEAD and that count only, never by its content, so exact
# evidence needs a clean checkout.
#
# `just rust-linux-26` takes a `bus`: `stall` (the default) adds a STALLING session
# bus; `off` is the validated-host arm, the 26.04 image with the container's own
# session. On `stall` a private dbus-daemon is the session bus and the activation of
# org.freedesktop.systemd1 never completes, so tmux 3.6 waits out its
# transient-scope timeout at every pane child spawn or respawn, as it does on a
# host whose user manager answers slowly. The stall arm PROVES the stall before
# it builds anything: a method call to that name must end in a reply timeout
# (NoReply) after at least two seconds, else the run stops with exit 4. The stall
# arm is the default since it went green (#267).
# These are arm64 lanes. The x86_64 proof of Ubuntu 26.04 is a human run on an
# x86_64 host; nothing here claims it.
# The gate on Ubuntu 24.04, native arm64, in a local container.
rust-linux: (_linux-gate "linux" LINUX_IMAGE "off")

# The gate on Ubuntu 26.04, native arm64: `just rust-linux-26` is the stalling-bus arm (#267), `just rust-linux-26 off` the validated-host arm.
rust-linux-26 bus="stall": (_linux-gate "linux26" LINUX_IMAGE_26 bus)

# The one body behind both lanes: `flavor` names the image and the cache
# volumes, `image` is the pinned base, `bus` is off or stall.
_linux-gate flavor image bus: _build-host
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ bus }}" in off|stall) ;; *) echo "Error: bus must be off or stall, not {{ bus }}" >&2; exit 2 ;; esac
    # The gate is a NATIVE arm64 container. On a non-arm64 daemon the fetched
    # aarch64 binaries would die in a cryptic exec format error, so the daemon
    # is probed first and anything else refuses with the reason.
    daemon_arch="$(docker run --rm --label ae.lane=linux {{ image }} uname -m)"
    if [ "$daemon_arch" != aarch64 ]; then
        echo "Error: the {{ flavor }} lane runs a native arm64 container; this Docker daemon is $daemon_arch; on a Linux host, just test is already the Linux gate" >&2
        exit 1
    fi
    sums() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
    uid="$(id -u)"
    lane="$(mktemp -d "${TMPDIR:-/tmp}/ae-linux-lane.XXXXXX")"
    # Cleanup makes the lane writable before removing it (C83): an archive
    # member extracted 0555 refuses its own unlink.
    trap 'status=$?; chmod -R u+w "$lane" 2>/dev/null || true; rm -rf "$lane"; exit "$status"' EXIT
    # just and rustup-init are fetched on the HOST and digest-checked here, then
    # bind-mounted read-only: the container needs no curl and fetches nothing
    # beyond what cargo and rustup themselves fetch.
    curl -fsSL --retry 3 -o "$lane/just.tar.gz" \
        "https://github.com/casey/just/releases/download/{{ JUST_VERSION }}/just-{{ JUST_VERSION }}-aarch64-unknown-linux-musl.tar.gz"
    printf '%s  %s\n' "{{ LINUX_JUST_SHA_ARM64 }}" "$lane/just.tar.gz" | sums -c - >/dev/null
    tar -xzf "$lane/just.tar.gz" -C "$lane" just
    curl -fsSL --retry 3 -o "$lane/rustup-init" \
        "https://static.rust-lang.org/rustup/archive/{{ RUSTUP_VERSION }}/aarch64-unknown-linux-gnu/rustup-init"
    printf '%s  %s\n' "{{ LINUX_RUSTUP_SHA_ARM64 }}" "$lane/rustup-init" | sums -c - >/dev/null
    chmod 0755 "$lane/rustup-init"
    # The volumes ARE the warm-run cache; creation and the ownership one-shot are
    # idempotent, and the chown runs only on a volume that is not already the
    # invoking uid, so a warm run never walks its tree again.
    for v in cargo rustup target; do
        docker volume create --label ae.lane=linux "ae-{{ flavor }}-arm64-$v" >/dev/null
        docker run --rm --label ae.lane=linux -v "ae-{{ flavor }}-arm64-$v:/own" {{ image }} \
            sh -c "[ \"\$(stat -c %u /own)\" = $uid ] || chown -R $uid:$uid /own"
    done
    # The image builds from an EMPTY context — the Dockerfile arrives on stdin —
    # so the checkout (whose target/ alone is gigabytes) is never sent to the daemon.
    # The in-container uid comes from the HOST: without the build arg the recipe
    # would rebuild as the default 1000, which ubuntu 24.04 already ships as the
    # `ubuntu` user — the run then cannot write its own volumes (rc=1 in seconds).
    docker build --build-arg UID="$(id -u)" -t ae-{{ flavor }}-arm64 - <<'DOCKERFILE'
    FROM {{ image }}
    LABEL ae.lane=linux
    RUN apt-get update \
            && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
                build-essential tmux git perl procps ca-certificates locales dbus \
            && rm -rf /var/lib/apt/lists/*
    # en_US.UTF-8 serves the collation arm (the non-C locale test is
    # INCONCLUSIVE without it). The run sets no LANG, so every run proves the
    # POSIX locale: ae and the fixtures start their tmux clients `-u` (#187).
    RUN locale-gen en_US.UTF-8
    # The in-container uid IS the invoking user's, so git accepts the bind-mounted
    # checkout as its own and no safe.directory override is needed. ubuntu 24.04
    # already ships a uid-1000 user, so a taken uid falls through to that one and
    # USER stays numeric; the name never matters (HOME is set on docker run).
    ARG UID=1000
    RUN useradd --create-home --uid "$UID" --user-group ae || true
    USER "$UID"
    DOCKERFILE
    repo="$(pwd -P)"
    # A worktree's .git is a FILE naming an absolute gitdir in the main checkout,
    # so tests that read history need that directory mounted at its own path too.
    gitdir="$(git rev-parse --git-common-dir)"
    case "$gitdir" in /*) ;; *) gitdir="$repo/$gitdir" ;; esac
    mounts=(-v "$repo:$repo:ro")
    [ "$gitdir" = "$repo/.git" ] || mounts+=(-v "$gitdir:$gitdir:ro")
    # Inside the container <repo>/target IS the arm64 target volume: the clippy
    # force-warn probes write under it (the checkout is :ro, and a read-only
    # bind cannot grow a mountpoint, so the directory is created on the host
    # first — gitignored). The host's own target/ is shadowed and never written;
    # a fresh worktree without one gets an empty directory to mount over.
    mkdir -p "$repo/target"
    mounts+=(-v "ae-{{ flavor }}-arm64-target:$repo/target")
    # The tree the container is about to test, as the host sees it. The container
    # compares these three before it runs anything.
    head="$(git rev-parse HEAD)"
    tree="$(git rev-parse "HEAD^{tree}")"
    dirty="$(git status --porcelain | wc -l | tr -d '[:space:]')"
    echo "==> ae-{{ flavor }} gate: started $(date -u +%Y-%m-%dT%H:%M:%SZ) head=$head tree=$tree dirty=$dirty bus={{ bus }}"
    start=$SECONDS
    rc=0
    # --init: without it the bash below is PID 1 — the kernel drops SIGTERM to
    # a PID 1 with no handler, so docker stop waits 10 s and then SIGKILLs, and
    # orphaned test processes (tmux servers, ae daemons) reparent to a bash that
    # may not reap them, so a zombie still answers ps and kill -0 to a liveness
    # proof. (Measured: a Ctrl-C on the docker CLI ends this run in NEITHER
    # configuration; a run is stopped with docker stop.)
    docker run --rm --init --label ae.lane=linux --cpus 4 --memory 8g \
        -v "$lane:/stage:ro" \
        "${mounts[@]}" \
        -v "ae-{{ flavor }}-arm64-cargo:/home/ae/.cargo" \
        -v "ae-{{ flavor }}-arm64-rustup:/home/ae/.rustup" \
        -e HOME=/home/ae \
        -e CARGO_HOME=/home/ae/.cargo -e RUSTUP_HOME=/home/ae/.rustup \
        -e CARGO_BUILD_JOBS=4 \
        -e NEXTEST_TEST_THREADS=4 \
        -e NEXTEST_PROFILE=linux \
        -e AE_LANE_HEAD="$head" -e AE_LANE_TREE="$tree" -e AE_LANE_DIRTY="$dirty" \
        -e AE_LANE_BUS={{ bus }} \
        -w "$repo" \
        ae-{{ flavor }}-arm64 \
        bash -c 'set -euo pipefail
            export PATH="/stage:/home/ae/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
            # Source identity first: the checkout mounted here must be the tree
            # the host recorded. git gets a config of its own that trusts this
            # directory (a bind mount can show a foreign owner); it is scoped to
            # these commands, so the suite keeps the environment it had.
            gitcfg="$(mktemp)"
            printf "[safe]\n\tdirectory = %s\n" "$PWD" > "$gitcfg"
            got_head="$(GIT_CONFIG_GLOBAL="$gitcfg" git rev-parse HEAD)"
            got_tree="$(GIT_CONFIG_GLOBAL="$gitcfg" git rev-parse "HEAD^{tree}")"
            got_dirty="$(GIT_CONFIG_GLOBAL="$gitcfg" git status --porcelain | wc -l | tr -d "[:space:]")"
            echo "==> mounted source: head=$got_head tree=$got_tree dirty=$got_dirty"
            [ "$got_head" = "$AE_LANE_HEAD" ] && [ "$got_tree" = "$AE_LANE_TREE" ] && [ "$got_dirty" = "$AE_LANE_DIRTY" ] || exit 3
            # The stalling bus, set up and proven BEFORE the first build step. The
            # service file names the systemd1 activation that never completes; the
            # daemon is the only bus this run sees; the proof is a method call to
            # that very name, which must end in a reply timeout after at least two
            # seconds. Anything else (an immediate unknown-service error, a refused
            # connection, a slow failure of another kind) is not the stall: exit 4.
            if [ "$AE_LANE_BUS" = stall ]; then
                svc="$(mktemp -d)"
                mkdir -p "$svc/dbus-1/services"
                printf "[D-BUS Service]\nName=org.freedesktop.systemd1\nExec=/bin/sleep 30\n" > "$svc/dbus-1/services/org.freedesktop.systemd1.service"
                XDG_DATA_HOME="$svc" dbus-daemon --session --fork --address=unix:path=/tmp/ae-lane-bus
                export DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/ae-lane-bus
                SECONDS=0
                err="$(dbus-send --session --print-reply --dest=org.freedesktop.systemd1 --reply-timeout=2500 /org/freedesktop/systemd1 org.freedesktop.DBus.Peer.Ping 2>&1 || true)"
                echo "==> stalling bus proof after ${SECONDS}s: $err"
                case "$err" in *DBus.Error.NoReply*) ;; *) exit 4 ;; esac
                if [ "$SECONDS" -lt 2 ]; then exit 4; fi
            fi
            # Idempotent bootstrap: rustup proxies land in the cargo volume and no
            # default toolchain is set — rust-toolchain.toml, read by rust-setup,
            # decides what is installed. A warm run re-probes and installs nothing.
            /stage/rustup-init -y --no-modify-path --profile minimal --default-toolchain none
            just rust-setup
            # The target volume is shared by every checkout, but the cargo
            # fingerprint does not see the checkout path (#190): without this
            # the gate could test the wrong tree build. Deps stay warm.
            cargo clean --locked -p ae
            just test' || rc=$?
    echo "==> ae-{{ flavor }} gate: rc=$rc wall=$((SECONDS - start))s"
    exit "$rc"

# THE x86_64 MUSL RELEASE BUNDLE EXECUTES ON REAL LINUX. `just bundles` can only
# byte-search a foreign-architecture core ("version proven by byte search, not
# by running it"); this smoke runs the bundle's ae-core in an amd64 container and
# compares `--version` with this tree's own version, derived at run time — never
# a pinned release. Emulation is the Docker VM's ambient QEMU binfmt; when it is
# missing the run FAILS LOUDLY below instead of passing silently. The bundle
# comes from ./dist and is verified against the SHA256SUMS `just bundles` wrote.
rust-linux-smoke:
    #!/usr/bin/env bash
    set -euo pipefail
    version="$(just version)"
    tarball="dist/ae-$version-linux-x86_64-musl.tar.gz"
    [ -f "$tarball" ] || { echo "Error: $tarball is missing — run: just bundles" >&2; exit 1; }
    sums() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
    line="$(grep -F " ae-$version-linux-x86_64-musl.tar.gz" dist/SHA256SUMS)" || {
        echo "Error: dist/SHA256SUMS has no entry for $tarball — rebuild: just bundles" >&2
        exit 1
    }
    lane="$(mktemp -d "${TMPDIR:-/tmp}/ae-linux-smoke.XXXXXX")"
    trap 'status=$?; chmod -R u+w "$lane" 2>/dev/null || true; rm -rf "$lane"; exit "$status"' EXIT
    printf '%s\n' "$line" | ( cd dist && sums -c - ) >/dev/null
    tar -xzf "$tarball" -C "$lane"
    if ! out="$(docker run --rm --label ae.lane=linux --platform linux/amd64 \
            -v "$lane:/bundle:ro" {{ LINUX_IMAGE }} \
            "/bundle/ae-$version-linux-x86_64-musl/ae-core" --version 2>&1)"; then
        echo "Error: the amd64 container could not run the musl core — amd64 emulation (QEMU binfmt) is missing in this Docker VM" >&2
        printf '%s\n' "$out" >&2
        exit 1
    fi
    got="${out%%$'\n'*}"
    [ "$got" = "ae $version" ] || { echo "Error: --version printed '$got', want 'ae $version'" >&2; exit 1; }
    echo "==> amd64 smoke ok: $got"

# bacon is deliberately NOT installed by rust-setup: a personal dev loop is not
# part of the bootstrap contract.

# Optional watch loop (requires bacon, installed separately)
rust-watch: _build-host
    bacon clippy-all
