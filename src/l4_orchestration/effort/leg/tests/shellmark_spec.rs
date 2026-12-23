//! The final effort reserve's own point, independent of reseat's stop proof.

use super::{Ctx, ServerId, applied_session, read};
use crate::harness_state::Release;
use crate::meta::Selector;
use crate::session_tmux::{Op, argv};
use crate::sgr::plain_text;
use crate::transport::{fixture_tmux, observe_watch_panes, run_tmux_op};
use std::path::PathBuf;

struct Fixture {
    dir: PathBuf,
    server: ServerId,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fixture_tmux::end(&self.server);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn shellmark_effort_point_is_ready_only_after_background_work_ends() {
    let dir = applied_session("shellmark-point");
    let fixture = Fixture {
        server: ServerId::Selected(Selector::Socket(dir.join("socket"))),
        dir,
    };
    let (ok, why) = run_tmux_op(&argv(
        &fixture.server,
        &Op::NewDaemonSession {
            name: "fx",
            work_dir: &fixture.dir.display().to_string(),
            command: &["exec sleep 60".to_owned()],
        },
    ));
    assert!(ok, "private fixture server: {why}");
    let panes = observe_watch_panes(&fixture.server, "fx").expect("fixture pane");
    let pane = panes.first().expect("single pane").pane_id.clone();
    let seat = read(&fixture.dir, "fx", "main").expect("retained seat");
    let ctx = Ctx {
        root: &fixture.dir,
        dir: fixture.dir.clone(),
        session: "fx".to_owned(),
        slot: "main".to_owned(),
        episode: super::EP,
        server: fixture.server.clone(),
        pane,
        identity: crate::meta::effort_identity(&seat.bytes, "main"),
    };
    let running = plain_text(include_str!(
        "../../../../../tests/fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"
    ));
    let ended = plain_text(include_str!(
        "../../../../../tests/fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
    ));
    assert!(ctx.point(&seat, &ended, &Release::Unproven).ready);
    assert!(!ctx.point(&seat, &running, &Release::Unproven).ready);
}
