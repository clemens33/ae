//! The resume trim keeps the witnesses a task's attribution was judged by.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the test owns its private fixture files"
)]

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const BIRTH: &str = "22222222-2222-4222-8222-222222222222";
const STRAY: &str = "55555555-5555-4555-8555-555555555555";
const OPEN: &str = "ae-20261202T100000Z-00000001";
const AT: &str = "2026-12-02T10:00:00Z";
const ROUTE: &str = r#""target":"worker","target_slot":"spawned.0","target_session":"fixture""#;

fn read(text: &str) -> Vec<crate::taskrec::Read> {
    let events: Vec<_> = text
        .lines()
        .filter_map(|line| crate::events::Event::parse_line(line).ok())
        .collect();
    crate::taskrec::fold(
        &events,
        crate::events::SessionKey::new("fixture", SESSION),
        crate::taskrec::Source::Registered,
    )
}

#[test]
fn an_old_unmatched_start_stays_with_its_open_task_so_it_still_reads_incomplete() {
    let root = std::env::temp_dir().join(format!("ae-taskrec-witness-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("sessions/fixture");
    std::fs::create_dir_all(&dir).expect("private session directory");
    std::fs::write(
        dir.join("meta"),
        format!("session=fixture\nsession_id={SESSION}\n"),
    )
    .expect("the session identity");
    let witness = format!(
        r#"{{"ts":"{AT}","actor":"watchdog","action":"conversation-new",{ROUTE},"target_session_id":"{SESSION}","ref":"spawned.0:{STRAY}:42 - pending"}}"#
    );
    let mut journal = vec![
        format!(
            r#"{{"ts":"{AT}","actor":"lead","actor_slot":"main","actor_session":"fixture","actor_session_id":"{SESSION}","action":"assign",{ROUTE},"target_session_id":"{SESSION}","ref":"{OPEN}","assign_launch":"{BIRTH}"}}"#
        ),
        format!(
            r#"{{"ts":"{AT}","actor":"lead","action":"worker-birth",{ROUTE},"target_session_id":"{SESSION}","birth_v":1,"birth":"{BIRTH}","birth_tool":"claude","birth_profile":"initial"}}"#
        ),
        witness.clone(),
    ];
    journal.extend((0..super::EVENTS_KEEP + 5).map(|index| {
        format!(r#"{{"ts":"{AT}","actor":"human","action":"memo","summary":"recent-{index}"}}"#)
    }));
    let text = journal.join("\n") + "\n";
    let before = read(&text);
    assert!(
        before[0].task.incomplete,
        "an unmatched start of the producer"
    );
    let path = dir.join("events.jsonl");
    std::fs::write(&path, &text).expect("seed the resume journal");
    super::trim_events(&dir);
    let trimmed = std::fs::read_to_string(&path).expect("the trimmed journal");
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        trimmed.lines().any(|line| line == witness),
        "headroom keeps the witness"
    );
    let after = read(&trimmed);
    assert_eq!(
        after[0].task.segments[0].profile.as_deref(),
        Some("initial")
    );
    assert!(
        after[0].task.incomplete,
        "the trim never makes an incomplete task read complete"
    );
}
