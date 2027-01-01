//! The held watchdog starts of a session stop a launch and a rename before
//! their first change, and a free lock lets both through.
use super::*;
use crate::support::{edit_once, evidence};

/// Hold what `ae refresh` holds for a whole run.
fn hold(rig: &Rig, session: &str) -> std::fs::File {
    let lock = rig.dir(session).join(".watchdog.start.lock");
    ae::store::lock(&lock, std::time::Duration::ZERO)
        .unwrap_or_else(|why| panic!("nobody else starts a watchdog: {why}"))
}

fn runs(rig: &Rig, session: &str) -> bool {
    rig.tmux(&["has-session", "-t", &format!("={session}")]).0
}

#[test]
fn a_launch_against_held_watchdog_starts_starts_nothing() {
    let rig = Rig::idle("sl-launch");
    rig.without_chat();
    let session = "slLaunch";
    let created = rig.launch(&["--local", session]);
    assert_eq!(created.0, Some(0), "{created:?}");
    let _keeper = bare_session(&rig, &rig.sock, "keeper");
    stop(&rig, session);
    let meta = rig.meta(session);
    let held = hold(&rig, session);
    let refused = rig.launch(&["--local", session]);
    assert_ne!(refused.0, Some(0), "{refused:?}");
    assert!(refused.2.contains("Nothing was started"), "{refused:?}");
    assert!(!runs(&rig, session), "no session was created");
    assert_eq!(rig.meta(session), meta, "the record is kept as it was");
    drop(held);
    let resumed = rig.launch(&["--local", session]);
    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    assert!(runs(&rig, session));
}

#[test]
fn a_rename_against_held_watchdog_starts_changes_nothing() {
    let rig = Rig::idle("sl-rename");
    rig.without_chat();
    let (old, new) = ("slOld", "slNew");
    let created = rig.launch(&["--local", old]);
    assert_eq!(created.0, Some(0), "{created:?}");
    let rename = || {
        ae().env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", &rig.scratch)
            .env("AE_HOME", &rig.home)
            .env("CONFIG_FILE", &rig.config)
            .env("TMUX_TMPDIR", &rig.scratch)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &rig.sock)
            .current_dir(&rig.project)
            .args(["rename", old, new])
            .output()
            .expect("the ae binary runs")
    };
    let meta = rig.meta(old);
    let held = hold(&rig, old);
    let refused = rename();
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(said.contains("Nothing was renamed."), "{said}");
    assert!(runs(&rig, old) && !runs(&rig, new));
    assert!(!rig.dir(new).exists());
    assert_eq!(rig.meta(old), meta);
    drop(held);
    let renamed = rename();
    assert!(renamed.status.success(), "{renamed:?}");
    assert!(runs(&rig, new) && !runs(&rig, old));
}

// B6: a running session that lost its watchdog says so, and `ae <name>` starts it again. The
// expected texts and counts come from the contract. Each lost watchdog is one that a real launch
// started and recorded; the test closes its pane, by its id on the rig's own server.

/// The commands that name a lost watchdog on stderr. `ae doctor` has a row instead.
const READS: [&[&str]; 5] = [
    &["list"],
    &["list", "--needs-attn"],
    &["list", "--json"],
    &["next"],
    &["brief"],
];

type Ran = (Option<i32>, String, String);

/// The one line of the readers, in the words a launch has for the same state.
fn notice(session: &str) -> String {
    format!("ae: '{session}' has no watchdog; run ae watchdog start {session}.")
}

/// How often each of [`READS`], and then `ae doctor`, names the lost watchdog of `session`.
#[track_caller]
fn notices_by(run: impl Fn(&[&str]) -> Ran, session: &str) -> Vec<usize> {
    let command = format!("ae watchdog start {session}");
    let mut counts = Vec::new();
    for args in READS {
        let (_, out, err) = run(args);
        assert!(!out.contains(&command), "{args:?} keeps its stdout: {out}");
        let named: Vec<&str> = err.lines().filter(|line| line.contains(&command)).collect();
        let exact = named.iter().all(|line| *line == notice(session));
        assert!(exact, "{args:?}: {err}");
        counts.push(named.len());
    }
    let (_, out, err) = run(&["doctor"]);
    assert!(!err.contains(&command), "doctor has a row, no line: {err}");
    let rows: Vec<&str> = out.lines().filter(|row| row.contains(&command)).collect();
    assert!(rows.iter().all(|row| row.starts_with("WARN ")), "{rows:?}");
    counts.push(rows.len());
    counts
}

fn notices(rig: &Rig, session: &str) -> Vec<usize> {
    notices_by(|args| public(rig, args), session)
}

const NAMED: [usize; 6] = [1; 6];
const SILENT: [usize; 6] = [0; 6];

/// A rig whose config asks for the watchdog.
fn watching_rig(tag: &str) -> Rig {
    let rig = Rig::idle(tag);
    let asks = edit_once(IDLE_CONFIG, "= false\n", "= true\nchat = off\n");
    assert!(std::fs::write(&rig.config, asks).is_ok(), "SETUP: a config");
    rig
}

/// The panes of `session` with the stamp `stamp`.
fn stamped(rig: &Rig, session: &str, stamp: &str) -> Vec<String> {
    let panes = rig.panes(session).into_iter();
    panes
        .filter(|(_, _, agent)| agent == stamp)
        .map(|(pane, _, _)| pane)
        .collect()
}

/// Launch `session` and wait until its watchdog has registered; the answer is its pid.
#[track_caller]
fn watched(rig: &Rig, session: &str) -> u32 {
    let ran = rig.launch(&["--local", session]);
    assert_eq!(ran.0, Some(0), "SETUP: {ran:?}");
    let dir = rig.dir(session);
    seat_recorded(
        |file| std::fs::read_to_string(dir.join(file)),
        Instant::now() + PANE_WAIT,
    );
    let pid = evidence("the pid of the watchdog", || {
        ae::watchdog_glue::read_pid(&dir).ok_or_else(|| "no pidfile".to_owned())
    });
    let meta = rig.meta(session);
    assert_eq!(meta.matches("\nwatchdog=true\n").count(), 1, "SETUP");
    assert_eq!(stamped(rig, session, "_watchdog").len(), 1, "SETUP");
    pid
}

/// Close the pane of the watchdog. The session, its seat and the events pane stay.
#[track_caller]
fn lose_watchdog(rig: &Rig, session: &str) {
    for pane in stamped(rig, session, "_watchdog") {
        assert!(rig.tmux(&["kill-pane", "-t", &pane]).0, "SETUP: {pane}");
    }
    assert!(runs(rig, session), "SETUP: the session stays");
    assert!(stamped(rig, session, "_watchdog").is_empty(), "SETUP");
    for kept in ["lead", "_events"] {
        assert_eq!(stamped(rig, session, kept).len(), 1, "SETUP: {kept} stays");
    }
}

#[track_caller]
fn restamp(rig: &Rig, pane: &str, stamp: &str) {
    let set = ["set-option", "-p", "-t", pane, "@ae_agent", stamp];
    assert!(rig.tmux(&set).0, "SETUP: {pane} is {stamp}");
}

/// Red on the base. Only the session that lost its watchdog is named, once in each command. The
/// answers, the exit codes and the rest of stderr stay as they were.
#[test]
fn b6_each_reader_names_a_lost_watchdog_once_and_changes_no_answer() {
    let rig = watching_rig("b6-readers");
    let (gone, kept) = ("b6Gone", "b6Kept");
    for session in [gone, kept] {
        watched(&rig, session);
        assert_eq!(notices(&rig, session), SILENT, "SETUP: {session}");
    }
    let before = READS.map(|args| public(&rig, args));
    // The seats run `sleep`, which has no screen that ae can read.
    let calm = "No confirmed requests. ae could not check 2 seats. Run ae list for details.\n";
    assert_eq!(before[1].1, calm, "SETUP: {:?}", before[1]);
    let doctor = public(&rig, &["doctor"]);
    lose_watchdog(&rig, gone);

    assert_eq!(notices(&rig, gone), NAMED);
    assert_eq!(notices(&rig, kept), SILENT, "the other one is watched");
    for (args, was) in READS.iter().zip(&before) {
        let now = public(&rig, args);
        assert_eq!(now.0, was.0, "{args:?}: the exit code: {now:?}");
        let rest = now.2.replace(&format!("{}\n", notice(gone)), "");
        assert_eq!(rest, was.2, "{args:?}: the rest of stderr");
        // The other answers hold ages.
        if matches!(args.last(), Some(&"--needs-attn" | &"next")) {
            assert_eq!(now.1, was.1, "{args:?}: the answer");
        }
        if args.contains(&"--json") {
            assert!(ae::json::parse(&now.1).is_ok(), "{}", now.1);
            assert!(!now.1.contains("\"watchdog"), "no new key: {}", now.1);
        }
    }
    let now = public(&rig, &["doctor"]);
    let failures = doctor
        .1
        .lines()
        .next_back()
        .and_then(|row| row.split_once(','));
    let (failures, _) = failures.unwrap_or_else(|| panic!("SETUP: {doctor:?}"));
    assert!(failures.ends_with(" failure(s)"), "SETUP: {failures}");
    assert!(now.0 == doctor.0 && now.1.contains(failures), "{now:?}");
}

/// Red on the base. The recorded row and the pane decide. The pid of another live process hides
/// nothing, the row of an older ae counts, `false` is a decision. A reader writes nothing.
#[test]
fn b6_a_foreign_pid_hides_nothing_and_a_reader_writes_nothing() {
    let rig = watching_rig("b6-pid");
    let session = "b6Pid";
    watched(&rig, session);
    lose_watchdog(&rig, session);
    let pidfile = ae::watchdog_glue::pidfile(&rig.dir(session));
    let foreign = format!("{}\n", std::process::id());
    assert!(std::fs::write(&pidfile, &foreign).is_ok(), "SETUP");
    let lock = rig.dir(session).join(".watchdog.start.lock");
    assert!(std::fs::remove_file(&lock).is_ok(), "SETUP: it is free");

    assert_eq!(notices(&rig, session), NAMED);
    let left = std::fs::read_to_string(&pidfile).unwrap_or_default();
    assert_eq!(left, foreign, "a reader leaves the pidfile");
    assert!(!lock.exists(), "a reader makes no lock file");

    let row = "\nwatchdog=true\n";
    let recorded = rig.meta(session);
    for (new, expected) in [("\nloop=true\n", NAMED), ("\nwatchdog=false\n", SILENT)] {
        let edited = edit_once(&recorded, row, new);
        assert!(std::fs::write(rig.dir(session).join("meta"), edited).is_ok());
        assert_eq!(notices(&rig, session), expected, "{new:?}");
    }
}

/// Red on the base. `ae <name>` starts the lost watchdog, once, and leaves the seat alone.
#[test]
fn b6_ae_name_starts_a_lost_watchdog_once() {
    let rig = watching_rig("b6-again");
    let session = "b6Again";
    let old = watched(&rig, session);
    let seat = stamped(&rig, session, "lead");
    let was = stamped(&rig, session, "_watchdog");
    let healthy = rig.launch(&["--local", session]);
    assert_eq!(healthy.0, Some(0), "SETUP: {healthy:?}");
    assert!(healthy.1.contains("is running. Attach with: "), "SETUP");
    assert_eq!(stamped(&rig, session, "_watchdog"), was, "SETUP");
    lose_watchdog(&rig, session);

    // Green on the base: another start holds the lock, or the caller wants no companion.
    let held = hold(&rig, session);
    assert_eq!(notices(&rig, session), SILENT, "a start works");
    let ran = rig.launch(&["--local", session]);
    assert_eq!((ran.0, &ran.1), (healthy.0, &healthy.1), "{ran:?}");
    assert!(!ran.2.contains("has no watchdog"), "{ran:?}");
    drop(held);
    let mut alone = rig.launch_command_no_autostart(&["--local", session]);
    assert!(alone.output().is_ok_and(|ran| ran.status.success()));
    assert!(stamped(&rig, session, "_watchdog").is_empty());

    let back = rig.launch(&["--local", session]);
    assert_eq!((back.0, &back.1), (healthy.0, &healthy.1), "{back:?}");
    let panes = stamped(&rig, session, "_watchdog");
    assert_eq!(panes.len(), 1, "one watchdog: {back:?}");
    let dir = rig.dir(session);
    let pid = evidence("a new pid", || match ae::watchdog_glue::read_pid(&dir) {
        Some(pid) if pid != old => Ok(pid),
        seen => Err(format!("{seen:?}")),
    });
    let again = rig.launch(&["--local", session]);
    assert_eq!((again.0, &again.1), (healthy.0, &healthy.1), "{again:?}");
    assert_eq!(stamped(&rig, session, "_watchdog"), panes, "no second one");
    assert_eq!(ae::watchdog_glue::read_pid(&dir), Some(pid));
    assert_eq!(stamped(&rig, session, "lead"), seat, "the seat stays");
    assert_eq!(notices(&rig, session), SILENT);
}

/// Red on the base at the last line. A stamped pane without a pid, or beside the pid of a dead one,
/// is a watchdog that starts now: nobody calls it lost, and nothing opens a second pane.
#[test]
fn b6_a_starting_watchdog_is_not_lost_and_gets_no_second_pane() {
    let rig = watching_rig("b6-twice");
    let session = "b6Twice";
    watched(&rig, session);
    lose_watchdog(&rig, session);
    // As a launch leaves the pane of a watchdog that has not registered yet.
    let split = "split-window -d -P -F #{pane_id} -t b6Twice sleep 600";
    let (_, pane) = rig.tmux(&split.split(' ').collect::<Vec<_>>());
    let pane = pane.trim().to_owned();
    restamp(&rig, &pane, "_watchdog");
    assert_eq!(stamped(&rig, session, "_watchdog"), [&*pane], "SETUP");
    let pidfile = ae::watchdog_glue::pidfile(&rig.dir(session));
    // No system gives a process this pid.
    assert!(std::fs::write(&pidfile, "4194999\n").is_ok(), "SETUP");
    assert_eq!(notices(&rig, session), SILENT, "beside a dead pid");
    assert!(std::fs::remove_file(&pidfile).is_ok(), "SETUP");
    assert_eq!(notices(&rig, session), SILENT, "without a pid");
    restamp(&rig, &pane, "_loop");
    assert_eq!(notices(&rig, session), SILENT, "a watchdog of an older ae");
    restamp(&rig, &pane, "_watchdog");
    let ran = rig.launch(&["--local", session]);
    assert_eq!(ran.0, Some(0), "{ran:?}");
    assert_eq!(stamped(&rig, session, "_watchdog"), [pane], "{ran:?}");
    let ran = public(&rig, &["watchdog", "start", session]);
    assert_eq!(stamped(&rig, session, "_watchdog").len(), 1, "{ran:?}");
}

/// Control, green on the base. Nobody names a session that its owner left without a watchdog, one
/// whose panes tmux does not list, a stopped one, or one whose server is gone.
#[test]
fn b6_a_chosen_or_unproved_absence_stays_silent() {
    let rig = watching_rig("b6-quiet");
    let (off, never, lost) = ("b6Off", "b6Never", "b6Lost");
    watched(&rig, off);
    let ran = public(&rig, &["watchdog", "stop", off]);
    assert_eq!((ran.0, ran.1.trim()), (Some(0), "Watchdog stopped."));
    let mut first = rig.launch_command_no_autostart(&["--local", never]);
    assert!(first.output().is_ok_and(|ran| ran.status.success()));
    assert!(!rig.meta(never).contains("\nwatchdog="), "SETUP: no row");
    for session in [off, never] {
        assert_eq!(notices(&rig, session), SILENT, "{session}");
    }
    let ran = rig.launch(&["--local", off]);
    assert_eq!(ran.0, Some(0), "{ran:?}");
    assert!(stamped(&rig, off, "_watchdog").is_empty(), "off stays off");

    watched(&rig, lost);
    lose_watchdog(&rig, lost);
    let bin = rig.scratch.join("deaf");
    let (fake, hit) = (bin.join("tmux"), bin.join("hit"));
    let deaf = format!(
        "#!/bin/sh\nfor word do [ \"$word\" = list-panes ] && {{ : > '{}'; exit 1; }}; done\n\
         PATH=${{PATH#*:}}\nexec tmux \"$@\"\n",
        hit.display()
    );
    assert!(std::fs::create_dir(&bin).is_ok() && std::fs::write(&fake, deaf).is_ok());
    let mode = std::fs::Permissions::from_mode(0o755);
    assert!(std::fs::set_permissions(&fake, mode).is_ok(), "SETUP");
    let path = format!("{}:{}", bin.display(), crate::cli::shadowed_path());
    let deafly = |args: &[&str]| {
        let mut command = ae();
        command.env("HOME", &rig.scratch).env("AE_HOME", &rig.home);
        command.env("TMUX_TMPDIR", &rig.scratch).env("PATH", &path);
        let ran = command.env_remove("TMUX").args(args).output();
        let ran = ran.unwrap_or_else(|why| panic!("the ae binary runs: {why}"));
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (ran.status.code(), text(&ran.stdout), text(&ran.stderr))
    };
    assert_eq!(notices_by(deafly, lost), SILENT, "tmux lists no panes");
    assert!(hit.is_file(), "SETUP: ae asked for the panes");
    stop(&rig, lost);
    assert_eq!(notices(&rig, lost), SILENT, "stopped");
    assert!(rig.tmux(&["kill-server"]).0, "SETUP");
    let all = public(&rig, &["list", "--all"]);
    assert!(!all.2.contains("has no watchdog"), "{all:?}");
    assert_eq!(notices(&rig, lost), SILENT, "no server");
}
