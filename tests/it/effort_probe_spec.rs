//! Scratch proof only, never merged: the repaired test under a slow tmux.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

static SLOW: AtomicBool = AtomicBool::new(false);

fn slow_tmux() {
    SLOW.store(true, Ordering::Relaxed);
}

/// A PATH whose tmux answers 0.4 s late, for the daemon alone: the load that
/// stretches a cycle between its `observed` line and its effort step.
pub(super) fn lag(rig: &Rig) -> Option<std::ffi::OsString> {
    use std::os::unix::fs::PermissionsExt as _;

    if !SLOW.load(Ordering::Relaxed) {
        return None;
    }
    let bin = rig.scratch.join("slow-bin");
    std::fs::create_dir_all(&bin).expect("slow bin");
    let shim = bin.join("tmux");
    std::fs::write(
        &shim,
        "#!/bin/sh\nPATH=${PATH#*:}\nexport PATH\nsleep 0.4\nexec tmux \"$@\"\n",
    )
    .expect("slow tmux");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let mut path = bin.into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").expect("PATH"));
    Some(path)
}

#[test]
fn green_01() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_02() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_03() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_04() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_05() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_06() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_07() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_08() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_09() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_10() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_11() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_12() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_13() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_14() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_15() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_16() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_17() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_18() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_19() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}

#[test]
fn green_20() {
    slow_tmux();
    super::missing_twin_is_named_once_and_headroom_inversion_disables_new_attempts();
}
