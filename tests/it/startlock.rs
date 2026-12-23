//! The held watchdog starts of a session stop a launch and a rename before
//! their first change, and a free lock lets both through.
use super::*;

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
