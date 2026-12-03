//! Task history retention must leave the operational request budget intact.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private fixture files"
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const BIRTH: &str = "22222222-2222-4222-8222-222222222222";
const NEXT: &str = "33333333-3333-4333-8333-333333333333";
const OTHER: &str = "44444444-4444-4444-8444-444444444444";
const OPEN: &str = "ae-20261202T100000Z-00000001";
const CLOSED: &str = "ae-20261202T100000Z-00000002";
const AT: &str = "2026-12-02T10:00:00Z";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "ae-taskrec-trim-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).expect("exclusively owned scratch root");
        let scratch = Self(root);
        let dir = scratch.session();
        std::fs::create_dir_all(&dir).expect("private session directory");
        std::fs::write(
            dir.join("meta"),
            format!("session=fixture\nsession_id={SESSION}\n"),
        )
        .expect("record the fixture session identity");
        scratch
    }

    fn session(&self) -> PathBuf {
        self.0.join("sessions/fixture")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn assign(id: &str, name: &str, slot: &str, launch: &str) -> String {
    format!(
        r#"{{"ts":"{AT}","actor":"lead","actor_slot":"main","actor_session":"fixture","actor_session_id":"{SESSION}","action":"assign","target":"{name}","target_slot":"{slot}","target_session":"fixture","target_session_id":"{SESSION}","ref":"{id}","assign_launch":"{launch}"}}"#
    )
}

fn birth(name: &str, slot: &str, launch: &str) -> String {
    format!(
        r#"{{"ts":"{AT}","actor":"lead","action":"worker-birth","target":"{name}","target_slot":"{slot}","target_session_id":"{SESSION}","birth_v":1,"birth":"{launch}","birth_tool":"claude","birth_profile":"initial"}}"#
    )
}

fn move_fact() -> String {
    format!(
        r#"{{"ts":"{AT}","actor":"lead","action":"seat-launch","target":"worker","target_slot":"spawned.0","target_session_id":"{SESSION}","seat_v":1,"seat_prior_launch":"{BIRTH}","seat_launch":"{NEXT}","seat_tool":"opencode","seat_profile":"second"}}"#
    )
}

fn start() -> String {
    format!(
        r#"{{"ts":"{AT}","actor":"watchdog","action":"conversation-new","target":"worker","target_slot":"spawned.0","target_session":"fixture","target_session_id":"{SESSION}","ref":"spawned.0:{NEXT}:42 - pending"}}"#
    )
}

fn reply() -> String {
    format!(
        r#"{{"ts":"{AT}","actor":"other","actor_slot":"spawned.1","actor_session":"fixture","actor_session_id":"{SESSION}","action":"reply","target":"lead","target_slot":"main","target_session":"fixture","target_session_id":"{SESSION}","ref":"{CLOSED}"}}"#
    )
}

fn ask(index: usize) -> String {
    format!(
        r#"{{"ts":"{AT}","actor":"lead","action":"ask","target":"worker","ref":"r{index:04}"}}"#
    )
}

fn ordinary(label: &str) -> String {
    format!(r#"{{"ts":"{AT}","actor":"human","action":"memo","summary":"{label}"}}"#)
}

fn trim(dir: &Path, mut old: Vec<String>) -> Vec<String> {
    old.extend((0..super::EVENTS_KEEP + 5).map(|index| ordinary(&format!("recent-{index}"))));
    let path = dir.join("events.jsonl");
    std::fs::write(&path, old.join("\n") + "\n").expect("seed the resume journal");
    super::trim_events(dir);
    let first = std::fs::read_to_string(&path).expect("read the trimmed journal");
    super::trim_events(dir);
    assert_eq!(
        std::fs::read_to_string(path).expect("read the twice-trimmed journal"),
        first,
        "successive trims preserve the retained evidence"
    );
    first.lines().map(str::to_owned).collect()
}

#[test]
fn taskrec_trim_keeps_old_activation_and_a_whole_closed_task_with_headroom() {
    let scratch = Scratch::new();
    let evidence = vec![
        assign(OPEN, "worker", "spawned.0", BIRTH),
        birth("worker", "spawned.0", BIRTH),
        move_fact(),
        start(),
        assign(CLOSED, "other", "spawned.1", OTHER),
        birth("other", "spawned.1", OTHER),
        reply(),
    ];
    let mut journal = vec![ordinary("outside-window")];
    journal.extend(evidence.clone());
    let kept = trim(&scratch.session(), journal);
    assert_eq!(
        &kept[..evidence.len()],
        evidence,
        "headroom keeps the open task's start attempt and the whole closed task"
    );
    assert_eq!(kept.len(), super::EVENTS_KEEP + evidence.len());
}

#[test]
fn taskrec_trim_at_the_cap_keeps_exactly_the_base_operational_requests() {
    let scratch = Scratch::new();
    let count = super::EVENTS_HOLD_MAX + 3;
    let opening = assign(OPEN, "worker", "spawned.0", BIRTH);
    let certificate = birth("worker", "spawned.0", BIRTH);
    let fact = move_fact();
    let activation = start();
    let mut journal: Vec<_> = (0..count).map(ask).collect();
    journal.extend([
        opening.clone(),
        certificate.clone(),
        fact,
        activation.clone(),
    ]);
    let kept = trim(&scratch.session(), journal);

    let request_rows: Vec<_> = kept
        .iter()
        .filter(|row| row.contains(r#""action":"ask""#) || **row == opening)
        .cloned()
        .collect();
    let last_asks = count - (super::EVENTS_HOLD_MAX - 1);
    let mut expected: Vec<_> = (last_asks..count).map(ask).collect();
    expected.push(opening);
    assert_eq!(
        request_rows, expected,
        "analytics cannot displace an open request"
    );
    assert!(kept.contains(&certificate), "birth is durable");
    assert!(kept.contains(&move_fact()), "seat-launch is durable");
    assert!(
        !kept.contains(&activation),
        "there is no spare activation budget"
    );
}
