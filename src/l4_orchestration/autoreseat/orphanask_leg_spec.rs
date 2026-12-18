//! Frozen acceptance spec for orphanask Goal 2 (unit seam: `orchestrator_in_flight`
//! and `orchestrator_exchange`).

#![allow(
    clippy::disallowed_methods,
    reason = "frozen orphanask acceptance spec owns isolated scratch session roots"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{orchestrator_exchange, orchestrator_in_flight};

const U_ORC: &str = "11111111-1111-4111-8111-111111111111";
const U_GONE: &str = "22222222-2222-4222-8222-222222222222";
const U_ARCH: &str = "33333333-3333-4333-8333-333333333333";
const U_OLD: &str = "44444444-4444-4444-8444-444444444444";
const U_NEW: &str = "55555555-5555-4555-8555-555555555555";
const U_LIVE: &str = "66666666-6666-4666-8666-666666666666";
const U_RENAMED: &str = "77777777-7777-4777-8777-777777777777";

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fleet {
    root: PathBuf,
    orc: PathBuf,
}

impl Fleet {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ae-orphanask-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sessions/orc")).expect("create orc session dir");
        let root = dir.canonicalize().expect("canonical scratch root");
        let orc = root.join("sessions/orc");
        fs::write(
            orc.join("meta"),
            format!(
                "schema=2\nsession=orc\nsession_id={U_ORC}\nmeta_agent=true\n\
                 seat.main=orchestrator\nlaunch_id.main=tok-orc\n"
            ),
        )
        .expect("write orc meta");
        Self { root, orc }
    }

    fn add_session(&self, name: &str, uuid: &str) -> PathBuf {
        let dir = self.root.join("sessions").join(name);
        fs::create_dir_all(&dir).expect("create target session dir");
        fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession={name}\nsession_id={uuid}\nseat.main=worker\n\
                 launch_id.main=tok-{name}\n"
            ),
        )
        .expect("write target meta");
        dir
    }

    fn archive_session(&self, name: &str, uuid: &str) {
        let dir = self.root.join("archive").join(uuid);
        fs::create_dir_all(&dir).expect("create archive dir");
        fs::write(
            dir.join("meta"),
            format!("session={name}\nsession_id={uuid}\narchived_at=2026-12-18T12:00:00Z\n"),
        )
        .expect("write archive meta");
        fs::write(dir.join("events.jsonl"), "").expect("write archive journal");
    }

    fn write_orc(&self, lines: &[String]) {
        let mut body = lines.join("\n");
        if !body.is_empty() {
            body.push('\n');
        }
        fs::write(self.orc.join("events.jsonl"), body).expect("write orc journal");
    }

    fn holds(&self) -> (Option<String>, Option<String>) {
        (
            orchestrator_in_flight(&self.orc, ("orc", "main", "orchestrator")),
            orchestrator_exchange(&self.orc, ("orc", "main", "orchestrator")),
        )
    }

    fn assert_held(&self, label: &str) {
        let (in_flight, exchange) = self.holds();
        assert!(in_flight.is_some(), "{label}: orchestrator_in_flight");
        assert!(exchange.is_some(), "{label}: orchestrator_exchange");
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        let sessions = self.root.join("sessions");
        let _ = fs::set_permissions(&sessions, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn opened_row(
    action: &str,
    id: &str,
    target: &str,
    target_slot: Option<&str>,
    target_session: Option<&str>,
    target_session_id: Option<&str>,
) -> String {
    let mut extra = String::new();
    for (key, value) in [
        ("target_slot", target_slot),
        ("target_session", target_session),
        ("target_session_id", target_session_id),
    ] {
        if let Some(val) = value {
            let _ = write!(extra, r#","{key}":"{val}""#);
        }
    }
    format!(
        "{{\"ts\":\"2026-12-18T12:00:00Z\",\"actor\":\"orchestrator\",\
         \"action\":\"{action}\",\"target\":\"{target}\",\"ref\":\"{id}\",\
         \"actor_slot\":\"main\",\"actor_session\":\"orc\",\
         \"actor_session_id\":\"{U_ORC}\",\"actor_launch_id\":\"tok-orc\"\
         {extra},\"summary\":\"q\"}}"
    )
}

#[test]
fn gone_and_archived_or_name_reused_target_sessions_do_not_hold_the_orchestrator() {
    let fleet = Fleet::new("exempt");
    fleet.archive_session("arch", U_ARCH);
    fleet.add_session("reused", U_NEW);

    for action in ["ask", "review"] {
        for (label, target_sess, target_uuid) in [
            ("gone", "gone", U_GONE),
            ("archived", "arch", U_ARCH),
            ("reused", "reused", U_OLD),
        ] {
            let id = format!("ae-20261218T120000Z-{action}-{label}");
            fleet.write_orc(&[opened_row(
                action,
                &id,
                "worker",
                Some("main"),
                Some(target_sess),
                Some(target_uuid),
            )]);
            assert_eq!(
                fleet.holds(),
                (None, None),
                "{action} to {label} target must not hold"
            );
        }
    }
}

#[test]
fn live_renamed_external_same_session_and_inbound_requests_stay_in_flight() {
    let fleet = Fleet::new("live");
    fleet.add_session("live", U_LIVE);
    fleet.add_session("after-rename", U_RENAMED);

    let inbound = format!(
        "{{\"ts\":\"2026-12-18T12:00:05Z\",\"actor\":\"colead\",\
         \"action\":\"ask\",\"target\":\"orchestrator\",\
         \"ref\":\"ae-20261218T120005Z-in\",\"actor_slot\":\"main\",\
         \"actor_session\":\"gone\",\"actor_session_id\":\"{U_GONE}\",\
         \"target_slot\":\"main\",\"target_session\":\"orc\",\
         \"target_session_id\":\"{U_ORC}\",\"summary\":\"q\"}}"
    );
    let cases = [
        (
            "live",
            opened_row(
                "ask",
                "ae-20261218T120001Z-live",
                "worker",
                Some("main"),
                Some("live"),
                Some(U_LIVE),
            ),
        ),
        (
            "renamed",
            opened_row(
                "review",
                "ae-20261218T120002Z-renamed",
                "worker",
                Some("main"),
                Some("before-rename"),
                Some(U_RENAMED),
            ),
        ),
        (
            "external-tg",
            opened_row(
                "ask",
                "ae-20261218T120003Z-tg",
                "telegram:42",
                None,
                None,
                None,
            ),
        ),
        (
            "same-session",
            opened_row(
                "ask",
                "ae-20261218T120004Z-same",
                "helper",
                Some("spawned.0"),
                Some("orc"),
                Some(U_ORC),
            ),
        ),
        ("inbound-from-gone", inbound),
    ];

    for (label, row) in cases {
        fleet.write_orc(&[row]);
        fleet.assert_held(label);
    }
}

#[test]
fn unknown_and_unreadable_targets_fail_closed_and_stay_in_flight() {
    let gone_row = |id: &str| {
        opened_row(
            "ask",
            id,
            "worker",
            Some("main"),
            Some("gone"),
            Some(U_GONE),
        )
    };

    let empty_id = Fleet::new("empty-id");
    empty_id.write_orc(&[opened_row(
        "ask",
        "ae-20261218T120006Z-empty",
        "worker",
        Some("main"),
        Some("gone"),
        Some(""),
    )]);
    empty_id.assert_held("empty id");

    let unrouted = Fleet::new("unrouted");
    unrouted.write_orc(&[opened_row(
        "ask",
        "ae-20261218T120007Z-unrouted",
        "mystery",
        Some("main"),
        None,
        None,
    )]);
    unrouted.assert_held("unrouted");

    let unreadable_meta = Fleet::new("meta-dir");
    fs::create_dir_all(unreadable_meta.root.join("sessions/other/meta")).expect("meta dir");
    unreadable_meta.write_orc(&[gone_row("ae-20261218T120008Z-metadir")]);
    unreadable_meta.assert_held("meta dir");

    let dup_id = Fleet::new("dup-id");
    let dup = dup_id.root.join("sessions/dup");
    fs::create_dir_all(&dup).expect("dup dir");
    fs::write(
        dup.join("meta"),
        format!("session=dup\nsession_id={U_LIVE}\nsession_id={U_NEW}\n"),
    )
    .expect("duplicate session_id");
    dup_id.write_orc(&[gone_row("ae-20261218T120009Z-dupid")]);
    dup_id.assert_held("duplicate id");

    let closed_root = Fleet::new("closed-root");
    closed_root.write_orc(&[gone_row("ae-20261218T120010Z-perm")]);
    let sessions = closed_root.root.join("sessions");
    let _ = fs::set_permissions(&sessions, fs::Permissions::from_mode(0o000));
    if fs::read_dir(&sessions).is_err() {
        closed_root.assert_held("unreadable root");
    }
    let _ = fs::set_permissions(&sessions, fs::Permissions::from_mode(0o700));

    let detached = Fleet::new("detached");
    let odd_dir = detached.root.join("detached/orc");
    fs::create_dir_all(&odd_dir).expect("non-sessions dir");
    fs::write(
        odd_dir.join("meta"),
        format!("session=orc\nsession_id={U_ORC}\n"),
    )
    .expect("detached meta");
    fs::write(
        odd_dir.join("events.jsonl"),
        format!("{}\n", gone_row("ae-20261218T120011Z-detached")),
    )
    .expect("detached journal");
    assert!(
        orchestrator_exchange(&odd_dir, ("orc", "main", "orchestrator")).is_some(),
        "non-sessions parent cannot prove state root"
    );
}
