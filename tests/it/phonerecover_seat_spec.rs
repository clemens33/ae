//! Seat recovery acceptance at the public binary. Each fixture owns a private
//! tmux server and uses actual chat asks, relays and requests verification.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private state, shell and tmux effects"
)]

use super::app_writer_spec::Rig;
use super::cli::ae;
use super::relay_chat_spec::{Out, events, words};
use ae::telegram::{
    Echoes,
    bridge::SharedChat,
    inbound::{Origin, Submit, Submitted},
    routing::Target,
};
use std::fs;
use std::path::Path;

const ROLE: &str = "orchestrator";
const CONFIG: &str = r#"
[profiles]
idle = "/bin/sleep 600"
raw = "/bin/sh -c 'printf "> "; stty raw -echo; exec cat -u >/dev/null'"

[roster]
lead = idle
orchestrator = raw

[workspace]
main = lead
layout = vertical
chat = off
watchdog = false
quota = off
auto_upgrade = off
"#;

fn run(rig: &Rig, pane: Option<&str>, args: &[&str]) -> Out {
    let mut cmd = ae();
    cmd.env("HOME", &rig.root)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", rig.root.join("config"))
        .env("TMUX_TMPDIR", &rig.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env("AE_NO_AUTOSTART", "1")
        .env("AE_SEND_DEFER_SEC", "1")
        .current_dir(&rig.root)
        .args(args);
    if let Some(pane) = pane {
        cmd.env("TMUX", format!("{},0,0", rig.socket.display()))
            .env("TMUX_PANE", pane);
    }
    let output = cmd.output().expect("private ae command");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn fixture(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    fs::write(rig.root.join("config"), CONFIG).expect("fixture profiles");
    // Match the context stamp that ordinary launch publishes for a relay target.
    let path = rig.tool.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("caller meta");
    fs::write(path, format!("{meta}context.main=1\ncontext.worker.0=1\n"))
        .expect("fixture context stamps");
    let out = run(&rig, None, &[ROLE, "--no-attach"]);
    assert_eq!(out.0, Some(0), "fixture role start: {}", words(&out));
    rig
}

fn uuid(dir: &Path) -> String {
    let bytes = fs::read(dir.join("meta")).expect("session meta");
    let uuid = ae::meta::first_value(&bytes, "session_id").expect("session UUID");
    std::str::from_utf8(uuid).expect("UUID text").to_owned()
}

fn live(rig: &Rig) -> Option<String> {
    rig.tmux(&["list-sessions", "-F", "#{session_name}|#{session_id}"])
        .lines()
        .filter_map(|line| line.split_once('|'))
        .find_map(|(name, id)| (name == ROLE).then(|| id.to_owned()))
}

fn role_pane(rig: &Rig) -> String {
    rig.tmux(&[
        "display-message",
        "-p",
        "-t",
        "=orchestrator:",
        "#{@ae_main_pane}",
    ])
    .trim()
    .to_owned()
}

fn ask(rig: &Rig, session: &str, pair: &[&str], body: &str, update: i64) -> String {
    let dir = rig.root.join("sessions").join(session);
    let chat = SharedChat {
        root: rig.root.clone(),
        echoes: Echoes::default(),
    };
    let target = Target {
        session: session.to_owned(),
        session_id: uuid(&dir),
        dir,
        pair: pair.iter().map(|name| (*name).to_owned()).collect(),
        seat: Some(pair[0].to_owned()),
    };
    let origin = Origin {
        update_id: update,
        date: ae::time::Timestamp::now().epoch(),
        from_id: "42".to_owned(),
    };
    let delivered = chat.submit(&target, body, &origin);
    assert!(
        matches!(
            delivered,
            Submitted::Sent { .. } | Submitted::Unconfirmed { .. }
        ),
        "fixture owner ask: {delivered:?}"
    );
    let id = origin.request_id();
    let proved = run(
        rig,
        None,
        &[&format!("@{session}"), "requests", "--verify", &id],
    );
    assert_eq!(proved.0, Some(0), "fixture owner proof: {}", words(&proved));
    id
}

fn restart(rig: &Rig, id: &str) -> Out {
    run(
        rig,
        Some(&rig.tool.pane),
        &[ROLE, "--restart", "--owner-input", id],
    )
}

#[test]
fn seat_start_uses_a_verified_unspent_owner_input_and_preserves_role_identity() {
    let rig = fixture("phone-seat-start");
    let dir = rig.root.join("sessions").join(ROLE);
    let role_uuid = uuid(&dir);
    let stop = run(&rig, None, &["stop", ROLE]);
    assert_eq!(stop.0, Some(0), "fixture pause: {}", words(&stop));
    assert!(live(&rig).is_none());
    let missing = restart(&rig, "ae-20270115T080000Z-0000ffff");
    assert_eq!(missing.0, Some(1), "{}", words(&missing));
    assert!(live(&rig).is_none());

    let negated = ask(
        &rig,
        &rig.home,
        &["lead", "colead"],
        "Do not start orchestrator",
        201,
    );
    let refused = restart(&rig, &negated);
    assert_eq!(refused.0, Some(1), "{}", words(&refused));
    assert!(live(&rig).is_none(), "negation started the role");

    let id = ask(
        &rig,
        &rig.home,
        &["lead", "colead"],
        "Starte orchestrator!",
        202,
    );
    let started = restart(&rig, &id);
    assert_eq!(started.0, Some(0), "{}", words(&started));
    assert!(
        started.1.contains("Orchestrator started"),
        "{}",
        words(&started)
    );
    assert!(started.1.contains(&id), "{}", words(&started));
    assert!(live(&rig).is_some());
    assert_eq!(uuid(&dir), role_uuid);

    let stop = run(&rig, None, &["stop", ROLE]);
    assert_eq!(stop.0, Some(0), "fixture pause: {}", words(&stop));
    assert!(live(&rig).is_none());
    let used = restart(&rig, &id);
    assert_eq!(used.0, Some(1), "{}", words(&used));
    assert!(words(&used).contains("already used"), "{}", words(&used));
    assert!(
        live(&rig).is_none(),
        "the spent input started another incarnation"
    );
}

#[test]
fn seat_restart_spends_the_proven_source_ask_once_across_distinct_relays() {
    let rig = fixture("phone-seat-bound");
    let role_dir = rig.root.join("sessions").join(ROLE);
    let role_uuid = uuid(&role_dir);
    let before = live(&rig).expect("fixture role running");
    let start_only = ask(
        &rig,
        &rig.home,
        &["lead", "colead"],
        "start the orchestrator",
        203,
    );
    let refused = restart(&rig, &start_only);
    assert_eq!(refused.0, Some(1), "{}", words(&refused));
    assert_eq!(live(&rig).as_ref(), Some(&before));

    let pane = role_pane(&rig);
    assert!(pane.starts_with('%'), "{pane:?}");
    let source = ask(&rig, ROLE, &[ROLE], "orchestrator neu starten", 204);
    let relay = || {
        let out = run(
            &rig,
            Some(&pane),
            &[
                &format!("@{ROLE}"),
                "relay",
                &rig.home,
                "--owner-input",
                &source,
                "--task",
                "Carry out the owner's explicit recovery request",
            ],
        );
        assert_eq!(out.0, Some(0), "fixture relay: {}", words(&out));
        let id = out.1.lines().next().expect("relay receipt").to_owned();
        let proved = run(
            &rig,
            None,
            &[&format!("@{}", rig.home), "requests", "--verify", &id],
        );
        assert_eq!(proved.0, Some(0), "fixture bound proof: {}", words(&proved));
        id
    };
    let first = relay();
    let second = relay();
    assert_ne!(first, second, "each relay opens a different local ask");

    let restarted = restart(&rig, &first);
    assert_eq!(restarted.0, Some(0), "{}", words(&restarted));
    assert!(
        restarted.1.contains("Orchestrator restarted"),
        "{}",
        words(&restarted)
    );
    assert!(
        restarted.1.contains("draft") && restarted.1.contains("lost"),
        "{}",
        words(&restarted)
    );
    let after = live(&rig).expect("role started again");
    assert_ne!(
        before, after,
        "a real restart replaces the tmux incarnation"
    );
    assert_eq!(
        uuid(&role_dir),
        role_uuid,
        "the durable role identity survives"
    );

    let used = restart(&rig, &second);
    assert_eq!(used.0, Some(1), "{}", words(&used));
    assert!(words(&used).contains("already used"), "{}", words(&used));
    assert_eq!(live(&rig).as_ref(), Some(&after));

    let audit = events(&role_dir);
    for action in ["orchestrator-restart", "orchestrator-restart-result"] {
        assert_eq!(
            audit
                .iter()
                .filter(
                    |row| row.action == action && row.reference.as_deref() == Some(source.as_str())
                )
                .count(),
            1,
            "{action} must cite the source owner input once"
        );
    }
}
