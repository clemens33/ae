//! `doctor`, `doctor --refresh`, `_check-deps`, `_shims-render` and `rename` —
//! against the real binary, real directories, and (where it must be) a real
//! tmux server.
//!
//! The report is unit-tested as a pure function of its facts; what these prove
//! is the part a function cannot: that the binary reads a real state root, that
//! a refresh republishes artifacts a pane can actually exec, and that a rename
//! moves the tmux session, the directory and the meta together.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::path::PathBuf;

use std::time::Instant;

use super::cli::{ae, helper};
use super::phase2::run_tmux;
use super::support::{PANE_WAIT, observe};

/// One isolated ae home with its own tmux socket.
struct Rig {
    scratch: PathBuf,
    home: PathBuf,
    sock: PathBuf,
    config: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let scratch = super::cli::OwnedScratch::root("doc", tag).keep();
        let home = scratch.join("aehome");
        assert!(
            std::fs::create_dir_all(home.join("sessions")).is_ok(),
            "a sessions root"
        );
        let config = scratch.join("config");
        // `/bin/sh` is the one launch command every platform this runs on has,
        // so the profile row resolves without installing a fake.
        assert!(
            std::fs::write(
                &config,
                "[profiles]\nsh = \"/bin/sh -c :\"\n\n[roster]\nlead = sh\n\n[workspace]\nmain = lead\nworkers = \n",
            )
            .is_ok(),
            "a config"
        );
        Self {
            sock: scratch.join("sock"),
            scratch,
            home,
            config,
        }
    }

    /// A session directory with a meta that records THIS rig's tmux socket.
    fn session(&self, name: &str, extra: &str) -> PathBuf {
        let dir = self.home.join("sessions").join(name);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
        let meta = format!(
            "schema=2\nsession={name}\nmode=local\norigin={origin}\nwork_dir={origin}\nlayout=vertical\nmain_pane=%0\ntmux_server={sock}\ntmux_server_kind=socket\nconfig={config}\n{extra}",
            origin = self.scratch.display(),
            sock = self.sock.display(),
            config = self.config.display(),
        );
        assert!(std::fs::write(dir.join("meta"), meta).is_ok(), "a meta");
        dir
    }

    /// Run the product binary against this rig's home.
    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let out = ae()
            .env("AE_HOME", &self.home)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(args)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(self.sock.clone()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.scratch)
    }

    /// The bare `ae <name> --no-attach` verb: a running session is reattached,
    /// never rebuilt — and the reattach asserts the owner's bindings.
    fn reattach(&self, name: &str) -> (Option<i32>, String, String) {
        let out = ae()
            .env("AE_HOME", &self.home)
            .env("CONFIG_FILE", &self.config)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args([name, "--no-attach"])
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

/// Guard: the tmux-dependent halves prove nothing without a real tmux.
fn skip() -> bool {
    let present = super::phase2::tmux_present(&super::cli::OwnedScratch::root("doc", "probe"));
    !present
}

/// Which level a label carries in a rendered report.
fn level_of(report: &str, label: &str) -> Option<String> {
    report.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let level = fields.next()?;
        (fields.next()? == label).then(|| level.to_owned())
    })
}

#[test]
fn doctor_reads_the_real_state_root_and_reports_a_stopped_session_as_an_orphan() {
    let rig = Rig::new("report");
    rig.session("parked", "");
    let (code, stdout, stderr) = rig.run(&[
        ae::cli::DOCTOR,
        "--global",
        &rig.config.display().to_string(),
    ]);
    assert_eq!(code, Some(0), "a clean install exits zero: {stderr}");
    assert!(stdout.starts_with("ae doctor\n\n"), "{stdout}");
    assert_eq!(
        level_of(&stdout, "config").as_deref(),
        Some("OK"),
        "the config parsed: {stdout}"
    );
    assert_eq!(
        level_of(&stdout, "workspace.main").as_deref(),
        Some("OK"),
        "{stdout}"
    );
    assert_eq!(
        level_of(&stdout, "agent:sh").as_deref(),
        Some("OK"),
        "the profile's executable resolved: {stdout}"
    );
    assert!(
        stdout.contains("OK    auto-upgrade   unavailable (checkout builds never auto-upgrade)"),
        "doctor reports policy without scheduling: {stdout}"
    );
    assert!(
        stdout.contains("OK    upgrade-check  not read for this binary shape"),
        "doctor reports last-check availability: {stdout}"
    );
    assert!(
        stdout.contains(
            "OK    reseat-cover   skipped (auto_reseat orchestrator only at a usage limit)"
        ),
        "this config has no auto_reseat row, so no profile is judged: {stdout}"
    );
    // The session is on disk and not running anywhere, which is the one thing
    // no running-scoped sensor can see.
    assert!(stdout.contains("no running session: parked"), "{stdout}");
    assert!(stdout.contains("orphans-hint"), "{stdout}");
    // Its meta names no core, so the pin row fires too.
    assert!(
        stdout.contains("session parked has no core bound"),
        "{stdout}"
    );
    // The reboot evidence: the host's boot time, and this session's own last
    // sign of life — which it has none of, so a vanished tmux socket could
    // never be proven gone for it.
    assert!(stdout.contains("boot           host booted "), "{stdout}");
    assert!(
        stdout.contains("last-live:parked no recorded live activity"),
        "{stdout}"
    );
    // Five warnings, and the count is pinned so a new row shows up here:
    // last-live:parked, orphans + its hint, core-pin + its hint. A single lead
    // needs no startup worker, so `workspace.workers` is none of them. No
    // `local-config` row: no project override sits beside the caller.
    assert!(stdout.ends_with("failure(s), 5 warning(s)\n"), "{stdout}");
    // The two roots are CREATED by the report.
    assert!(rig.home.join("worktrees").is_dir(), "the worktrees root");
}

#[test]
fn doctor_fails_and_exits_one_when_the_config_is_missing() {
    let rig = Rig::new("noconfig");
    let (code, stdout, _) = rig.run(&[
        ae::cli::DOCTOR,
        "--global",
        &rig.scratch.join("absent").display().to_string(),
    ]);
    assert_eq!(code, Some(1), "{stdout}");
    assert_eq!(
        level_of(&stdout, "config").as_deref(),
        Some("FAIL"),
        "{stdout}"
    );
    assert_eq!(
        level_of(&stdout, "workspace.workers").as_deref(),
        Some("WARN"),
        "an unread config proves no single lead: {stdout}"
    );
}

/// smalls177 (23): a checkout run reads the global config that `CONFIG_FILE` names, as the other
/// verbs do, and `--global` wins over it.
#[test]
fn smalls177_doctor_reads_the_declared_config_file_and_global_wins() {
    let rig = Rig::new("declared");
    // Both files have a profile of their own, and the declared file one line that doctor warns of.
    let mut declared = std::fs::read_to_string(&rig.config).expect("base config");
    declared.push_str("auto_restart_orchestrator = maybe\n");
    std::fs::write(&rig.config, declared).expect("declared config");
    let own = rig.home.join("config");
    std::fs::write(
        &own,
        "[profiles]\nathome = \"/bin/sh -c :\"\n\n[roster]\nlead = athome\n\n[workspace]\nmain = lead\nworkers = \n",
    )
    .expect("the config of the state root");
    let read = |declared: bool, tail: &[&str]| {
        let mut doctor = ae();
        doctor
            .env("AE_HOME", &rig.home)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg(ae::cli::DOCTOR)
            .args(tail);
        if declared {
            doctor.env("CONFIG_FILE", &rig.config);
        }
        let out = doctor.output().expect("the ae binary should run");
        let report = String::from_utf8_lossy(&out.stdout).into_owned();
        let levels = [
            "agent:sh",
            "agent:athome",
            "workspace.auto_restart_orchestrator",
        ]
        .map(|label| level_of(&report, label));
        (levels, report)
    };
    let ok = || Some("OK".to_owned());
    let (levels, report) = read(true, &[]);
    assert_eq!(
        levels,
        [ok(), None, Some("WARN".to_owned())],
        "the declared file: {report}"
    );
    // A third file, so that the flag is told from both paths above.
    let named = rig.scratch.join("named-config");
    std::fs::write(
        &named,
        "[profiles]\nthird = \"/bin/sh -c :\"\n\n[roster]\nlead = third\n\n[workspace]\nmain = lead\nworkers = \n",
    )
    .expect("the named config");
    let named = named.display().to_string();
    let (levels, report) = read(true, &["--global", &named]);
    assert_eq!(levels, [None, None, None], "--global wins: {report}");
    assert_eq!(level_of(&report, "agent:third"), ok(), "{report}");
    let (levels, report) = read(false, &[]);
    assert_eq!(levels, [None, ok(), None], "no CONFIG_FILE: {report}");
}

/// The layout is the one a launch from here reads: the project file wins.
#[test]
fn doctor_accepts_a_single_lead_without_workers_and_still_warns_for_a_pair() {
    let rig = Rig::new("soloworkers");
    let global = std::fs::read_to_string(&rig.config).expect("config");
    let project = rig.scratch.join("project-config");
    let layout = |value: &str| {
        if value.is_empty() {
            String::new()
        } else {
            format!("layout = {value}\n")
        }
    };
    for (shared, own, expected) in [
        ("", "", "OK"),
        ("lead-solo", "", "OK"),
        ("vertical", "", "OK"),
        ("lead-pair", "", "WARN"),
        ("lead-pair", "lead-solo", "OK"),
        ("lead-solo", "lead-pair", "WARN"),
    ] {
        std::fs::write(&rig.config, format!("{global}{}", layout(shared))).expect("global");
        std::fs::write(&project, format!("[workspace]\n{}", layout(own))).expect("project");
        let (_, stdout, stderr) = rig.run(&[
            ae::cli::DOCTOR,
            "--global",
            &rig.config.display().to_string(),
            "--local",
            &project.display().to_string(),
        ]);
        let read = ["config", "workspace.workers"].map(|label| level_of(&stdout, label));
        assert_eq!(
            read.each_ref().map(Option::as_deref),
            [Some("OK"), Some(expected)],
            "global={shared:?} project={own:?}: {stdout}{stderr}"
        );
    }
}

#[test]
fn doctor_refuses_an_unknown_flag_as_a_usage_error() {
    let rig = Rig::new("badflag");
    let (code, stdout, stderr) = rig.run(&[ae::cli::DOCTOR, "--frobnicate"]);
    assert_eq!(code, Some(2), "usage errors exit two: {stdout}");
    assert!(stderr.contains("Usage: ae doctor"), "{stderr}");
    assert!(stdout.is_empty(), "nothing was reported: {stdout}");
}

#[test]
fn doctor_refresh_republishes_the_shims_the_manifest_and_the_core_pin() {
    let rig = Rig::new("refresh");
    let dir = rig.session("stale", "ae_core=/nonexistent\nae_core_version=1999.1.1\n");
    // A helper from a previous version, to prove the set is rewritten and not
    // merely topped up.
    assert!(std::fs::write(dir.join("send"), "#!/bin/sh\nexit 7\n").is_ok());

    let (code, stdout, stderr) = rig.run(&[
        ae::cli::DOCTOR,
        "--refresh",
        "stale",
        "--global",
        &rig.config.display().to_string(),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        stdout.contains("refresh:stale") && stdout.contains("refreshed session helpers"),
        "{stdout}"
    );

    // The WHOLE helper set, and every one of them a link to the core doing the
    // refresh — including the one that was a stale regular file.
    let refresher = std::fs::canonicalize(env!("CARGO_BIN_EXE_ae")).unwrap_or_default();
    for helper in ae::shim::HELPERS {
        let path = dir.join(helper.name);
        let kind = std::fs::symlink_metadata(&path)
            .unwrap_or_else(|why| panic!("{} was not published ({why})", helper.name));
        assert!(kind.file_type().is_symlink(), "{} is a link", helper.name);
        let target = std::fs::read_link(&path).unwrap_or_default();
        assert_eq!(
            std::fs::canonicalize(&target).unwrap_or_default(),
            refresher,
            "{} points at the refreshing core",
            helper.name
        );
    }

    // The pin now names the binary that did the refresh, at its version.
    let meta = std::fs::read_to_string(dir.join("meta")).unwrap_or_default();
    assert!(
        meta.contains(&format!("ae_core_version={}", ae::VERSION)),
        "{meta}"
    );
    assert!(
        meta.contains(&format!("ae_version={}", ae::VERSION)),
        "{meta}"
    );
    assert!(!meta.contains("ae_core=/nonexistent"), "{meta}");
    // And the manifest is back, naming the session.
    let manifest = std::fs::read_to_string(dir.join("workspace.md")).unwrap_or_default();
    assert!(manifest.contains("Session: stale"), "{manifest}");
}

#[test]
fn doctor_refresh_names_a_session_it_cannot_find_and_fails() {
    let rig = Rig::new("refreshmiss");
    let (code, stdout, _) = rig.run(&[
        ae::cli::DOCTOR,
        "--refresh",
        "ghost",
        "--global",
        &rig.config.display().to_string(),
    ]);
    assert_eq!(code, Some(1), "{stdout}");
    assert!(stdout.contains("session 'ghost' not found"), "{stdout}");
}

#[test]
fn shims_render_publishes_a_set_a_pane_can_exec() {
    let rig = Rig::new("shims");
    let dir = rig.session("shimmed", "");
    let (code, _, stderr) = rig.run(&[ae::cli::SHIMS_RENDER, &dir.display().to_string()]);
    assert_eq!(code, Some(0), "{stderr}");

    // RUN one: the whole point of a shim is that a pane execs it by path.
    let out = helper(&dir.join("state"))
        .env_remove("TMUX_PANE")
        .arg("not-a-state")
        .output()
        .unwrap_or_else(|why| panic!("the shim should run: {why}"));
    assert_eq!(
        out.status.code(),
        Some(2),
        "the core answered with its usage"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Usage: state"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn shims_render_refuses_a_directory_that_is_not_there() {
    let rig = Rig::new("shimsmiss");
    let (code, _, stderr) = rig.run(&[
        ae::cli::SHIMS_RENDER,
        &rig.scratch.join("absent").display().to_string(),
    ]);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("no session directory"), "{stderr}");
}

#[test]
fn check_deps_takes_no_argument_and_passes_on_a_machine_with_tmux() {
    // ae ships no interpreter, so there is no version of one to supply and none
    // to refuse on.
    let rig = Rig::new("deps");
    let (code, _, stderr) = rig.run(&[ae::cli::CHECK_DEPS, "--bash-major", "5"]);
    assert_eq!(code, Some(2), "a flag nothing supplies is a usage error");
    assert!(stderr.contains("Usage: _check-deps"), "{stderr}");

    if skip() {
        return;
    }
    let (code, _, stderr) = rig.run(&[ae::cli::CHECK_DEPS]);
    assert_eq!(code, Some(0), "tmux is present: {stderr}");
}

#[test]
fn rename_moves_the_tmux_session_the_directory_and_the_meta_together() {
    if skip() {
        return;
    }
    let rig = Rig::new("rename");
    // This hand-planted session has no monitor helpers or panes, so it models
    // the supported watchdog-disabled shape while this test isolates rename's
    // tmux/directory/meta transaction.
    let dir = rig.session("before", "watchdog=false\n");
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "before", "-n", "lead"])
            .0,
        "a live session to rename"
    );
    // A verdict already on the session, as a watchdog would have published it.
    for (name, value) in [
        (ae::theme::ATTENTION_RANK_OPTION, "9"),
        (ae::theme::ATTENTION_GLYPH_OPTION, "LIVE"),
    ] {
        assert!(
            rig.tmux(&["set-option", "-t", "before", name, value]).0,
            "seeding {name}"
        );
    }
    // The rename opens a monitor window here too, whose helper this session
    // lacks, so the window closes by itself once its pane's child has failed to
    // run it. That can take a second or more (#267): the hook names the close.
    let unlinked = rig.home.join("window-unlinked");
    let note = format!(
        "run-shell \"printf '%s\\n' '#{{hook_session_name}}|#{{hook_window_name}}' >> {}\"",
        unlinked.display()
    );
    assert!(
        rig.tmux(&["set-hook", "-t", "before", "window-unlinked", &note])
            .0,
        "a hook naming each closed window"
    );

    let (code, stdout, stderr) = rig.run(&[ae::cli::RENAME, "before", "after"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("Renamed 'before' → 'after'"), "{stdout}");

    let (_, names) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(names.lines().any(|line| line == "after"), "{names}");
    assert!(!names.lines().any(|line| line == "before"), "{names}");

    let moved = rig.home.join("sessions").join("after");
    assert!(moved.is_dir(), "the state directory moved");
    let alias_meta = std::fs::symlink_metadata(&dir).expect("old alias entry exists");
    assert!(
        alias_meta.file_type().is_symlink(),
        "the old directory is a symlink alias, not a real directory"
    );
    assert_eq!(
        std::fs::read_link(&dir).expect("readlink of alias"),
        moved,
        "the alias targets the new directory directly"
    );
    let meta = std::fs::read_to_string(moved.join("meta")).unwrap_or_default();
    assert!(meta.contains("session=after\n"), "{meta}");
    // The manifest carries the name, so it is re-rendered under it.
    let manifest = std::fs::read_to_string(moved.join("workspace.md")).unwrap_or_default();
    assert!(manifest.contains("Session: after"), "{manifest}");
    // Windows are named for their first agent, not the session. Renaming the
    // session must leave that stable identity alone.
    let closed = format!("after|{}", ae::theme::MONITOR_WINDOW);
    observe(
        |_| {
            std::fs::read_to_string(&unlinked)
                .map_or_else(|_| (false, String::new()), |text| (true, text))
        },
        &[],
        Instant::now() + PANE_WAIT,
        |text| text.lines().any(|line| line == closed),
    );
    let (listed, windows) = rig.tmux(&["list-windows", "-t", "after", "-F", "#{window_name}"]);
    assert!(listed, "{windows}");
    assert_eq!(windows.trim(), "lead", "{windows}");
    let (_, line) = rig.tmux(&["show-options", "-v", "-t", "after", "status-format[0]"]);
    assert!(!line.contains(ae::theme::ATTENTION_GLYPH_OPTION), "{line}");
    assert!(!line.contains("before"), "{line}");
    // The rename re-renders the LAYOUT and leaves the verdicts alone: those are
    // the watchdog's, and every other session on this server sorts its fleet
    // strip on them. A rename that re-seeded them would make this session claim
    // to be stale, on its own bar and on everyone else's.
    let published = |name: &str| {
        rig.tmux(&["show-options", "-v", "-t", "after", name])
            .1
            .trim_end_matches('\n')
            .to_owned()
    };
    assert_eq!(published(ae::theme::ATTENTION_RANK_OPTION), "9");
    assert_eq!(published(ae::theme::ATTENTION_GLYPH_OPTION), "LIVE");
}

#[test]
fn rename_refuses_a_target_that_is_already_live_and_moves_nothing() {
    if skip() {
        return;
    }
    let rig = Rig::new("renametaken");
    rig.session("src", "");
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "src"]).0,
        "the source"
    );
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "dst"]).0,
        "the target"
    );

    let (code, stdout, stderr) = rig.run(&[ae::cli::RENAME, "src", "dst"]);
    assert_eq!(code, Some(1), "{stdout}");
    assert!(stderr.contains("session 'dst' already exists"), "{stderr}");
    let (_, names) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(names.lines().any(|line| line == "src"), "{names}");
    assert!(
        rig.home.join("sessions").join("src").is_dir(),
        "the source directory stayed"
    );
}

/// Slice A: a stopped source without a stable UUID refuses explicitly rather
/// than minting one implicitly — the legacy-shape fixture below carries no
/// `session_id`, and the rename must not invent it.
#[test]
fn rename_refuses_a_source_without_a_stable_uuid() {
    let rig = Rig::new("renamedead");
    rig.session("parked", "");
    let (code, _, stderr) = rig.run(&[ae::cli::RENAME, "parked", "elsewhere"]);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("no stable session UUID"), "{stderr}");
    assert!(
        !rig.home.join("sessions").join("elsewhere").exists(),
        "nothing was created"
    );
}

/// The `--refresh all` sweep, which is what a human runs after an upgrade.
#[test]
fn doctor_refresh_all_visits_every_session_it_can_find() {
    let rig = Rig::new("refreshall");
    for name in ["one", "two"] {
        rig.session(name, "");
    }
    let (code, stdout, stderr) = rig.run(&[
        ae::cli::DOCTOR,
        "--refresh",
        "--global",
        &rig.config.display().to_string(),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    for name in ["one", "two"] {
        assert!(stdout.contains(&format!("refresh:{name}")), "{stdout}");
        assert!(
            rig.home.join("sessions").join(name).join("send").is_file(),
            "{name} got its shims"
        );
    }
}

/// A state root with nothing in it is a WARN, not a failure.
#[test]
fn doctor_refresh_with_no_sessions_says_so_without_failing() {
    let rig = Rig::new("refreshempty");
    let (code, stdout, _) = rig.run(&[
        ae::cli::DOCTOR,
        "--refresh",
        "--global",
        &rig.config.display().to_string(),
    ]);
    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("no existing sessions found in"), "{stdout}");
}

/// The report's own path facts must be the root the caller named, not a
/// hard-coded home.
#[test]
fn the_report_names_the_state_root_it_actually_read() {
    let rig = Rig::new("roots");
    let (_, stdout, _) = rig.run(&[
        ae::cli::DOCTOR,
        "--global",
        &rig.config.display().to_string(),
    ]);
    let sessions = rig.home.join("sessions").display().to_string();
    assert!(stdout.contains(&sessions), "{stdout}");
}

/// PIN (d): a reattach asserts the owner's bindings — doctor reads intact;
/// unbinding one root key turns that server's row into a Warn naming it.
#[test]
fn doctor_reports_the_input_map_intact_then_names_an_unbound_key() {
    if skip() {
        return;
    }
    let rig = Rig::new("bindings");
    rig.session("clicks", "watchdog=false\n");
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "clicks", "-n", "lead"])
            .0,
        "a live session to reattach"
    );
    let (code, stdout, stderr) = rig.reattach("clicks");
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let sock = rig.sock.display().to_string();
    let row_for = |report: &str| {
        report
            .lines()
            .find(|line| line.contains("tmux.bindings") && line.contains(&sock))
            .map(str::to_owned)
    };
    let doctor = || {
        rig.run(&[
            ae::cli::DOCTOR,
            "--global",
            &rig.config.display().to_string(),
        ])
        .1
    };
    let intact = row_for(&doctor()).expect("a row for the rig server");
    assert!(intact.starts_with("OK"), "{intact}");
    assert!(intact.contains("bound to this ae"), "{intact}");

    assert!(
        rig.tmux(&["unbind-key", "-T", "root", "MouseDown1Status"])
            .0,
        "the breakage"
    );
    let broken = row_for(&doctor()).expect("a row for the rig server");
    assert!(broken.starts_with("WARN"), "{broken}");
    assert!(broken.contains("missing root MouseDown1Status"), "{broken}");
    assert!(broken.contains("reassert with"), "{broken}");
}

#[test]
fn doctor_names_each_refused_orchestrator_wake_row_once() {
    let rig = Rig::new("wake-rows");
    let mut config = std::fs::read_to_string(&rig.config).expect("base config");
    config.push_str(include_str!("../fixtures/orchestrator/wake.config"));
    std::fs::write(&rig.config, config).expect("scheduled wake config");
    let (code, stdout, stderr) = rig.run(&[
        ae::cli::DOCTOR,
        "--global",
        &rig.config.display().to_string(),
    ]);
    assert_eq!(
        code,
        Some(0),
        "row warnings leave doctor usable: {stdout}{stderr}"
    );
    let report = format!("{stdout}\n{stderr}");
    let warnings: Vec<_> = report
        .lines()
        .filter(|line| line.contains("[orchestrator_wake]"))
        .collect();
    let expected = [
        "bad.module",
        "no-equals-line",
        "verb",
        "short-time",
        "bad-hour",
        "bad-minute",
        "bad-number",
        "zero",
        "too-long",
        "same-end",
        "reverse",
        "no-pipe",
        "no-prompt",
        "first",
    ];
    assert_eq!(warnings.len(), expected.len(), "{report}");
    for row in expected {
        assert_eq!(
            warnings.iter().filter(|line| line.contains(row)).count(),
            1,
            "one warning for row {row}: {report}"
        );
    }
}

/// The words of a seat that runs a release newer than the measured one.
const NEWER: &str = "newer than the measured release; ae may misread its screen";

/// What doctor says of a live seat that runs `binary` in `release`: the exit code, the level of
/// its version row and the text behind the seat's name.
fn version_row(rig: &Rig, binary: &str, release: &str) -> (Option<i32>, String, String) {
    rig.session(
        "drift",
        &format!(
            "seat.main=lead\nprofile.main=sh\nagent_bin.main={binary}\nversion.main={release}\n"
        ),
    );
    let (code, stdout, stderr) = rig.run(&[
        ae::cli::DOCTOR,
        "--global",
        &rig.config.display().to_string(),
    ]);
    let row = stdout.lines().find_map(|line| {
        let (level, rest) = line.split_once(' ')?;
        let rest = rest.trim_start().strip_prefix("seat-version")?;
        let told = rest.trim_start().strip_prefix("drift:lead ")?;
        Some((level.to_owned(), told.to_owned()))
    });
    let (level, told) =
        row.unwrap_or_else(|| panic!("no version row of {binary} {release}: {stdout}{stderr}"));
    (code, level, told)
}

/// The measured release of a tool with its last number moved by `step`.
fn beside(measured: &str, step: i64) -> String {
    let (head, last) = measured
        .rsplit_once('.')
        .unwrap_or_else(|| panic!("a dotted release: {measured}"));
    let last: i64 = last
        .parse()
        .unwrap_or_else(|why| panic!("the last number of {measured}: {why}"));
    format!("{head}.{}", last + step)
}

/// A newer client may draw another screen than the one that ae's captures prove, so ae can misread
/// a seat and nobody learns why (#22). doctor says so in the row of that seat. This ends the rule
/// that doctor judges no release. A warning never changes the exit code.
#[test]
fn doctor_warns_of_a_seat_that_runs_a_newer_release_than_the_measured_one() {
    if skip() {
        return;
    }
    let rig = Rig::new("newer");
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "drift", "-n", "lead"])
            .0,
        "a live session"
    );
    for (binary, tool) in [
        ("claude", ae::tool::ToolKind::Claude),
        ("codex", ae::tool::ToolKind::Codex),
    ] {
        let measured = tool
            .measured_version()
            .unwrap_or_else(|| panic!("a measured release of {binary}"));
        let (control, level, told) = version_row(&rig, binary, measured);
        assert_eq!(
            (control, level.as_str()),
            (Some(0), "OK"),
            "the control: {told}"
        );
        let major = measured.split('.').next().unwrap_or_default();
        let major: u32 = major
            .parse()
            .unwrap_or_else(|why| panic!("the first number of {measured}: {why}"));
        for release in [
            beside(measured, 1),
            // As a text, 2.1.1358 would stand before 2.1.358.
            beside(measured, 1000),
            format!("{}.0.0", major + 1),
            format!("{major}.999"),
            format!("{measured}.1"),
            format!("{}-beta.1", beside(measured, 1)),
        ] {
            let (code, level, told) = version_row(&rig, binary, &release);
            assert_eq!(level, "WARN", "{binary} {release}: {told}");
            let cell = format!("{binary} {release} (measured {measured})");
            assert!(
                told.contains(&cell) && told.contains(NEWER),
                "{binary} {release}: {told}"
            );
            assert_eq!(code, control, "{binary} {release} fails no doctor");
        }
    }
}

/// The other half of the ruling: an older release, the measured one, a start that measured nothing
/// and a tool without a measured release stay OK.
#[test]
fn doctor_warns_of_no_seat_that_runs_no_newer_release() {
    if skip() {
        return;
    }
    let rig = Rig::new("nonewer");
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "drift", "-n", "lead"])
            .0,
        "a live session"
    );
    let claude = ae::tool::ToolKind::Claude
        .measured_version()
        .unwrap_or_else(|| panic!("a measured release of claude"));
    // The measured release only grows, so a literal of today stays an older one.
    for (binary, release) in [
        ("claude", claude.to_owned()),
        ("claude", format!("{claude}+build.7")),
        ("claude", format!("{claude}.0")),
        ("claude", format!("{claude}-beta.1")),
        ("claude", "2.1.357".to_owned()),
        // As a text, 2.1.9 would stand behind 2.1.358.
        ("claude", "2.1.9".to_owned()),
        ("claude", "1.99.999".to_owned()),
        ("codex", "0.179.9".to_owned()),
        ("codex", "0.99.0".to_owned()),
        ("claude", "unknown timeout".to_owned()),
        // A program that ae cannot classify has no measured release.
        ("codex-work", "999.0.0".to_owned()),
    ] {
        let (code, level, told) = version_row(&rig, binary, &release);
        assert_eq!(
            (code, level.as_str()),
            (Some(0), "OK"),
            "{binary} {release}: {told}"
        );
        assert!(!told.contains("newer"), "{binary} {release}: {told}");
    }
}
