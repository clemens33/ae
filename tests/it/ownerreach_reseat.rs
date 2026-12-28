// Frozen ownerreach addendum. Include at EOF of tests/it/autoreseat.rs.
//
// Oracle: rulings A1 and A3 of 28 December 2026. How an automatic move of a seat ended is a notice
// of ae for the owner. It reaches the owner from every session, through the proven and running
// orchestrator, once, and it names the session: the phone shows only the label `orchestrator`.
//
// RED on `59d56f319`, which writes it into the own session: both. The rows without an orchestrator
// are pinned by `a_move_is_said_once_and_told_to_the_lead_after_its_outcome` above.
#[cfg(test)]
mod ownerreach_reseat {
    use super::*;
    use std::path::{Path, PathBuf};

    include!("ownerreach_phone.rs");

    /// The proven orchestrator runs beside the session of `rig`. Returns its session directory.
    fn with_a_role(rig: &Rig) -> PathBuf {
        let dir = rig.scratch.join("sessions/orchestrator");
        std::fs::create_dir_all(&dir).expect("SETUP: the session of the orchestrator");
        let start = "exec sleep 600";
        let (is_up, said) = rig.tmux(&["new-session", "-d", "-s", "orchestrator", start]);
        assert!(is_up, "SETUP: {said}");
        let role = role_rows(&rig.scratch);
        let meta = format!(
            "schema=2\nsession=orchestrator\nsession_id=0199c0de-bbbb-4890-abcd-ef0123456789\n\
             mode=local\nlayout=vertical\ntmux_server_kind=socket\ntmux_server={}\n\
             seat.main=chief\nprofile.main=fake-claude\nagent_bin.main=claude\n\
             launch_id.main=start-role\n{role}",
            rig.sock.display()
        );
        std::fs::write(dir.join("meta"), meta).expect("SETUP: its meta");
        std::fs::write(dir.join("events.jsonl"), "").expect("SETUP: its journal");
        dir
    }

    /// The phone got one message with the words `about`, in each scope of the bridge.
    #[track_caller]
    fn is_on_the_phone_once(rig: &Rig, role: &Path, about: &str) -> String {
        let told = phone_gets(role, "");
        assert_eq!(told.len(), 1, "one message: {told:?}\n{}", rig.events());
        for part in [about, rig.session.as_str()] {
            assert!(told[0].contains(part), "{part}: {}", told[0]);
        }
        let twice = phone_gets(&rig.dir, "");
        assert!(twice.is_empty(), "twice with `also`: {twice:?}");
        told[0].clone()
    }

    /// Kills: an end that stays in a session which the bridge does not cover, one in both journals,
    /// and one that leaves the owner to guess the session.
    #[test]
    fn the_end_of_a_move_in_any_session_reaches_the_phone_once() {
        let (rig, _pane) = limited("reachmove", "on", "fake-opencode");
        let role = with_a_role(&rig);
        let (code, out, err) = leg(&rig, "spawned.0", KEY);
        assert_eq!(code, Some(0), "out={out} err={err}");
        one_outcome(&rig, DONE_ACTION);
        is_on_the_phone_once(&rig, &role, "scout moved fake-claude -> fake-opencode");
    }

    /// Kills: a way to the phone that only a move which worked takes.
    #[test]
    fn a_move_that_is_held_in_any_session_reaches_the_phone_once() {
        let (rig, pane) = limited("reachheld", "on", "fake-opencode");
        let role = with_a_role(&rig);
        rig.mark_busy(&pane);
        let (code, out, err) = leg(&rig, "spawned.0", KEY);
        assert_eq!(code, Some(1), "out={out} err={err}");
        one_outcome(&rig, HELD_ACTION);
        let said = is_on_the_phone_once(&rig, &role, "scout not moved yet");
        assert!(said.contains("Next: "), "what comes next: {said}");
    }
}
