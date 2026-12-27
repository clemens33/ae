//! Resume retention keeps a vendor block notice receipt while its block
//! stands (quarantine2, lead ruling 3): the cut that a stop and a resume run
//! must not make the next watchdog tell the lead again.

use std::fmt::Write as _;

const RECORD: &str = "version=1\ntool=muse\nclient=muse\nsince=1788858600\nkind=billing\nseat=ember\nreason=Billing verification failed\n";

fn receipt(identity: &str) -> String {
    format!(
        r#"{{"ts":"2026-09-08T09:10:00Z","actor":"watchdog","action":"{}","ref":"{identity}#main"}}"#,
        crate::vendorblock::NOTICE_ACTION
    )
}

/// A fleet root with one session and one standing client-muse block.
fn fleet(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, String) {
    let root = std::path::PathBuf::from(format!(
        "/tmp/ae-blocknotice-trim-{}-{tag}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("sessions").join("s");
    std::fs::create_dir_all(&dir).expect("session dir");
    std::fs::create_dir_all(root.join("vendorblock")).expect("block dir");
    std::fs::write(root.join("vendorblock/client-muse.rec"), RECORD).expect("record");
    let record = crate::vendorblock::parse(RECORD.as_bytes()).expect("parses");
    (root, dir, record.identity())
}

fn seed(dir: &std::path::Path, first: &str) {
    let mut text = format!("{first}\n");
    for index in 1..=super::EVENTS_KEEP + 5 {
        let _ = writeln!(text, "{{\"seq\":{index}}}");
    }
    std::fs::write(dir.join("events.jsonl"), text).expect("journal");
}

fn journal(dir: &std::path::Path) -> String {
    #[allow(
        clippy::disallowed_methods,
        reason = "test reads the journal it trimmed"
    )]
    let text = std::fs::read_to_string(dir.join("events.jsonl")).expect("journal");
    text
}

#[test]
fn a_resume_trim_keeps_the_receipt_of_a_standing_block() {
    let (root, dir, identity) = fleet("stands");
    let line = receipt(&identity);
    seed(&dir, &line);

    super::trim_events(&dir);

    let kept = journal(&dir);
    assert!(kept.starts_with(&format!("{line}\n")), "{}", &kept[..200]);
    assert_eq!(kept.lines().count(), super::EVENTS_KEEP + 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_resume_trim_keeps_the_own_seats_drawn_block_while_it_stands() {
    let (root, dir, identity) = fleet("drawn");
    let line = format!(
        r#"{{"ts":"2026-09-08T09:10:00Z","actor":"watchdog","action":"{}","ref":"{identity}"}}"#,
        crate::vendorblock::WRITTEN_ACTION
    );
    seed(&dir, &line);

    super::trim_events(&dir);

    assert!(journal(&dir).starts_with(&format!("{line}\n")));
    let _ = std::fs::remove_dir_all(root);
}

/// The asks a refusal names outlive every trim while they are open, so an old
/// receipt must too, or the next refusal tells the same set twice.
#[test]
fn a_resume_trim_keeps_an_old_relay_refusal_and_its_receipt() {
    let (root, dir, _) = fleet("relaycap");
    let row = |actor: &str, action: &str| {
        format!(
            r#"{{"ts":"2020-01-01T00:00:00Z","actor":"{actor}","action":"{action}","target":"lead","target_slot":"main","target_session":"s","summary":"ae-20200101T000000Z-00000001"}}"#
        )
    };
    let lines = format!(
        "{}\n{}",
        row("ae:relay", "relay-cap-waiting"),
        row("watchdog", "relay-cap-told")
    );
    seed(&dir, &lines);

    super::trim_events(&dir);

    let kept = journal(&dir);
    assert!(kept.starts_with(&format!("{lines}\n")));
    assert_eq!(kept.lines().count(), super::EVENTS_KEEP + 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_resume_trim_drops_the_receipt_of_a_cleared_or_replaced_block() {
    for (tag, stale) in [
        ("cleared", None),
        (
            "replaced",
            Some(RECORD.replace("since=1788858600", "since=1788858700")),
        ),
    ] {
        let (root, dir, identity) = fleet(tag);
        match stale {
            None => std::fs::remove_file(root.join("vendorblock/client-muse.rec")).expect("clear"),
            Some(body) => {
                std::fs::write(root.join("vendorblock/client-muse.rec"), body).expect("reblock");
            }
        }
        seed(&dir, &receipt(&identity));

        super::trim_events(&dir);

        let kept = journal(&dir);
        assert!(!kept.contains(crate::vendorblock::NOTICE_ACTION), "{tag}");
        assert_eq!(kept.lines().count(), super::EVENTS_KEEP, "{tag}");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn dialoganswer_resume_retains_only_the_receipt_of_the_standing_or_unreadable_source() {
    const UUID: &str = "d1410a00-1111-4111-8111-111111111111";
    const EPISODE: &str = "dg-20261222T060000Z-00000001";
    let receipt = format!(
        r#"{{"ts":"2026-12-22T06:00:00Z","actor":"watchdog","action":"dialog-stuck-notice","target":"lead","target_slot":"main","ref":"{EPISODE}#main","summary":"source={UUID} name=former agent=orch"}}"#
    );
    for (tag, should_keep) in [("open", true), ("unreadable", true), ("closed", false)] {
        let (root, dir, _) = fleet(&format!("dialog-{tag}"));
        let source = root.join("sessions/renamed");
        std::fs::create_dir_all(&source).expect("source directory");
        std::fs::write(source.join("meta"), format!("session=renamed\nsession_id={UUID}\nseat.main=orch\nmeta_agent=true\nlocal_config={}\n", root.join("orchestrator.config").display())).expect("renamed source identity");
        let mut rows = format!(
            r#"{{"ts":"2026-12-22T06:00:00Z","actor":"watchdog","action":"dialog-stuck","target":"orch","target_slot":"main","target_session":"former","target_session_id":"{UUID}","target_pane":"%4","ref":"{EPISODE}","summary":"cause=unknown-3 start=main:d1410a01-1111-4111-8111-111111111111:123 start_at=TueDec220600002026 frame=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef profile=fake-codex"}}"#
        );
        rows.push('\n');
        if tag == "closed" {
            writeln!(rows, r#"{{"ts":"2026-12-22T06:01:00Z","actor":"watchdog","action":"dialog-stuck-cleared","target":"orch","target_slot":"main","target_session":"renamed","target_session_id":"{UUID}","target_pane":"%4","ref":"{EPISODE}","summary":"why=recovered"}}"#).expect("closed row");
        }
        if tag == "unreadable" {
            std::fs::create_dir(source.join("events.jsonl")).expect("non-file journal");
        } else {
            std::fs::write(source.join("events.jsonl"), rows).expect("source journal");
        }
        seed(&dir, &receipt);
        super::trim_events(&dir);
        let kept = journal(&dir);
        assert_eq!(kept.contains(&receipt), should_keep, "{tag}");
        assert_eq!(
            kept.lines().count(),
            super::EVENTS_KEEP + usize::from(should_keep),
            "{tag}"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn dialoganswer_resume_keeps_receipt_when_source_meta_cannot_prove_its_uuid() {
    const UUID: &str = "d1410a00-1111-4111-8111-111111111111";
    const OTHER: &str = "d1410a00-2222-4222-8222-222222222222";
    const EPISODE: &str = "dg-20261222T060000Z-00000001";
    let receipt = format!(
        r#"{{"ts":"2026-12-22T06:00:00Z","actor":"watchdog","action":"dialog-stuck-notice","target":"lead","target_slot":"main","ref":"{EPISODE}#main","summary":"source={UUID} name=former agent=orch"}}"#
    );
    for (tag, id, keep) in [
        ("unreadable-meta", None, true),
        ("damaged-meta", Some("not-a-uuid"), true),
        ("other-uuid", Some(OTHER), false),
    ] {
        let (root, dir, _) = fleet(&format!("dialog-{tag}"));
        std::fs::write(
            dir.join("meta"),
            "session=s\nsession_id=d1410a00-3333-4333-8333-333333333333\n",
        )
        .expect("the recipient has a known different uuid");
        let source = root.join("sessions/renamed");
        std::fs::create_dir_all(&source).expect("source directory");
        if let Some(id) = id {
            std::fs::write(
                source.join("meta"),
                format!("session=renamed\nsession_id={id}\n"),
            )
            .expect("source meta");
        } else {
            std::fs::create_dir(source.join("meta")).expect("non-file meta");
        }
        std::fs::write(
            source.join("events.jsonl"),
            format!(
                r#"{{"ts":"2026-12-22T06:00:00Z","actor":"watchdog","action":"dialog-stuck","target":"orch","target_slot":"main","target_session":"former","target_session_id":"{UUID}","target_pane":"%4","ref":"{EPISODE}","summary":"cause=unknown-3 start=main:d1410a01-1111-4111-8111-111111111111:123 start_at=TueDec220600002026 frame=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef profile=fake-codex"}}"#
            ) + "\n",
        )
        .expect("the source journal still contains the open episode");
        seed(&dir, &receipt);
        super::trim_events(&dir);
        let kept = journal(&dir);
        assert_eq!(kept.contains(&receipt), keep, "{tag}");
        assert_eq!(kept.lines().count(), super::EVENTS_KEEP + usize::from(keep));
        let _ = std::fs::remove_dir_all(root);
    }
}
