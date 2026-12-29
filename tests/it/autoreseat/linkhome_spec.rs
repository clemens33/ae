use super::{HELD_ACTION, KEY, leg, limited, one_outcome};
use std::fs;
use std::os::unix::fs::symlink;

include!("../ownerreach_phone.rs");

#[test]
fn a_move_notice_reaches_the_orchestrator_only_through_its_own_linked_home() {
    for (tag, proven) in [
        ("linked", true),
        ("foreign", false),
        ("norole", false),
        ("wrongfile", false),
    ] {
        let (rig, pane) = limited(tag, "on", "fake-opencode");
        let alias = rig.scratch.join("linked-home");
        symlink(".", &alias).expect("a second spelling of the state home");
        let rows = role_rows(&alias);
        let role = match tag {
            "foreign" => {
                let other = rig.scratch.join("foreign");
                fs::create_dir(&other).expect("another home");
                let overlay = other.join("orchestrator.config");
                symlink(alias.join("orchestrator.config"), &overlay).expect("shared overlay");
                format!("meta_agent=true\nlocal_config={}\n", overlay.display())
            }
            "norole" => rows.replace("meta_agent=true\n", ""),
            "wrongfile" => rows.replace("orchestrator.config", "config"),
            _ => rows,
        };
        let dir = rig.scratch.join("sessions/orchestrator");
        fs::create_dir_all(&dir).expect("orchestrator session");
        let (up, said) = rig.tmux(&["new-session", "-d", "-s", "orchestrator", "exec sleep 600"]);
        assert!(up, "{said}");
        let meta = format!(
            "schema=2\nsession=orchestrator\nsession_id=0199c0de-bbbb-4890-abcd-ef0123456789\n\
             mode=local\nlayout=vertical\ntmux_server_kind=socket\ntmux_server={}\n\
             seat.main=chief\nprofile.main=fake-claude\nagent_bin.main=claude\n\
             launch_id.main=start-role\n{role}",
            rig.sock.display()
        );
        fs::write(dir.join("meta"), meta).expect("orchestrator metadata");
        fs::write(dir.join("events.jsonl"), "").expect("orchestrator journal");
        rig.mark_busy(&pane);
        let (code, out, err) = leg(&rig, "spawned.0", KEY);
        assert_eq!(code, Some(1), "{tag}: out={out} err={err}");
        one_outcome(&rig, HELD_ACTION);
        let (heard, silent) = if proven {
            (&dir, &rig.dir)
        } else {
            (&rig.dir, &dir)
        };
        let told = phone_gets(heard, "scout not moved yet");
        assert_eq!(told.len(), 1, "{tag}: {told:?}\n{}", rig.events());
        assert!(phone_gets(silent, "").is_empty(), "{tag}: duplicate");
    }
}
