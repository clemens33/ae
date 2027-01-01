#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about \
              what PRODUCT code may reach"
)]
// Driver units (#253 b4, supplementary): the restart publication's identity CAS.
mod effort_publish {
    use super::super::{EffortProof, effort_identity, publish_effort};
    use super::Scratch;
    use crate::tool::ToolKind;

    const SID: &str = "11111111-1111-4111-8111-111111111111";
    const META: &str = "session_id=11111111-1111-4111-8111-111111111111\nsession=fx\n\
        work_dir=/w\norigin=/o\nconfig=/c/config\nseat.main=lead\nprofile.main=opus55x\n\
        client.main=cc\nagent_bin.main=claude\n\
        harness_session.main=22222222-2222-4222-8222-222222222222\n\
        harness_session_prior.main=claude:33333333-3333-4333-8333-333333333333\n\
        config_home.main=/h\nconfig_home_base.main=/b\nlaunch_id.main=tok-1\n\
        work_dir.main=/s\neffort.main=old\nseat.worker.0=colead\nprofile.worker.0=sol\n\
        launch_time.main=5\ngoal=keep\n";

    fn proof() -> EffortProof<'static> {
        EffortProof {
            session_id: SID,
            slot: "main",
            agent: "lead",
            tool: ToolKind::Claude,
            launch_id: "tok-1",
            rows: vec![b"effort.main=old".to_vec()],
        }
    }

    /// Publish `new` against META's identity into a meta that now reads `text`.
    fn publish(tag: &str, text: &str) -> (bool, String) {
        let scratch = Scratch::new(tag);
        std::fs::write(scratch.0.join("meta"), text).expect("owned meta fixture");
        let identity = effort_identity(META.as_bytes(), "main");
        let done = publish_effort(&scratch.0, &proof(), &identity, Some("new"));
        let after = std::fs::read_to_string(scratch.0.join("meta")).expect("meta");
        (done, after)
    }

    const ROWS: [&str; 15] = [
        "session_id=11111111-1111-4111-8111-111111111111",
        "session=fx",
        "work_dir=/w",
        "origin=/o",
        "config=/c/config",
        "seat.main=lead",
        "profile.main=opus55x",
        "client.main=cc",
        "agent_bin.main=claude",
        "harness_session.main=22222222-2222-4222-8222-222222222222",
        "harness_session_prior.main=claude:33333333-3333-4333-8333-333333333333",
        "config_home.main=/h",
        "config_home_base.main=/b",
        "launch_id.main=tok-1",
        "work_dir.main=/s",
    ];

    #[test]
    fn a_changed_identity_or_account_row_refuses_the_publication_and_writes_nothing() {
        for row in ROWS {
            let key = row.split('=').next().expect("a keyed row");
            for (how, text) in [
                ("changed", META.replacen(row, &format!("{key}=other"), 1)),
                (
                    "duplicated",
                    META.replacen(row, &format!("{row}\n{row}"), 1),
                ),
                ("emptied", META.replacen(row, &format!("{key}="), 1)),
                ("cr", META.replacen(row, &format!("{row}\r"), 1)),
                ("removed", META.replacen(&format!("{row}\n"), "", 1)),
                ("bare", META.replacen(row, &format!("{row}\n{key}"), 1)),
                ("bare-cr", META.replacen(row, &format!("{row}\n{key}\r"), 1)),
            ] {
                let (done, after) = publish(&format!("effp-{how}"), &text);
                assert!(!done, "{how} {key}");
                assert_eq!(after, text, "{how} {key}: nothing written");
            }
        }
    }

    #[test]
    fn an_unrelated_row_change_still_publishes() {
        for text in [
            META.to_owned(),
            META.replacen("goal=keep", "goal=other", 1),
            META.replacen("profile.worker.0=sol", "profile.worker.0=x", 1),
            META.replacen("launch_time.main=5", "launch_time.main=9", 1),
            format!("{META}observed_model.main=gpt-x\nharness_session.worker.0=other\n"),
        ] {
            let (done, after) = publish("effp-unrelated", &text);
            assert!(done, "{text}");
            assert_eq!(
                after,
                format!("{}effort.main=new\n", text.replace("effort.main=old\n", ""))
            );
        }
    }
}

// Frozen P2 owner tests: real locks, real journal append and publication.
mod effort_resume_spec {
    use super::super::{
        Discard, EffortProof, RewriteError, discard_effort, discard_error,
        record_fallback_fresh_discarding,
    };
    use super::Scratch;
    use crate::tool::ToolKind;

    const SID: &str = "11111111-1111-4111-8111-111111111111";
    const CONV: &str = "22222222-2222-4222-8222-222222222222";
    const NEW: &str = "33333333-3333-4333-8333-333333333333";
    const ROWS: &str = "effort.main=old\neffort.main\neffort.main=duplicate\r\n";
    const LINE: &str = "{\"ts\":\"2023-11-14T22:13:20Z\",\"actor\":\"watchdog\",\"action\":\"effort-discarded\",\"target\":\"lead\",\"target_slot\":\"main\",\"target_session\":\"fixture\",\"target_session_id\":\"11111111-1111-4111-8111-111111111111\",\"ref\":\"\",\"summary\":\"off\"}";
    const STAMPED_LINE: &str = "{\"ts\":\"2023-11-14T22:13:20Z\",\"actor\":\"watchdog\",\"action\":\"effort-discarded\",\"target\":\"lead\",\"target_slot\":\"main\",\"target_session\":\"fixture\",\"target_session_id\":\"11111111-1111-4111-8111-111111111111\",\"ref\":\"\",\"summary\":\"off\",\"schema_version\":1}";

    fn original() -> String {
        format!(
            "session_id={SID}\nseat.main=lead\nagent_bin.main=claude\nlaunch_id.main=tok-1\nharness_session.main={CONV}\n{ROWS}effort.spawned.0=foreign\ngoal=keep me\n"
        )
    }
    fn proof() -> EffortProof<'static> {
        EffortProof {
            session_id: SID,
            slot: "main",
            agent: "lead",
            tool: ToolKind::Claude,
            launch_id: "tok-1",
            rows: ROWS
                .split_terminator('\n')
                .map(|line| line.as_bytes().to_vec())
                .collect(),
        }
    }
    fn fixture(tag: &str, text: &str) -> Scratch {
        let scratch = Scratch::new(tag);
        std::fs::write(scratch.0.join("meta"), text).expect("owned meta fixture");
        scratch
    }
    fn journal(scratch: &Scratch) -> String {
        std::fs::read_to_string(scratch.0.join("events.jsonl")).unwrap_or_default()
    }
    fn fallback(
        scratch: &Scratch,
        proof: &EffortProof<'_>,
        id: &str,
    ) -> (Result<(), RewriteError>, Discard) {
        record_fallback_fresh_discarding(
            &scratch.0,
            "main",
            "lead",
            ToolKind::Claude,
            "tok-1",
            id,
            Some(NEW),
            proof,
            LINE,
        )
    }

    #[test]
    fn effort_resume_owned_discard_removes_all_raw_rows_and_only_its_slot() {
        let old = original();
        let scratch = fixture("effp2-discard", &old);
        assert!(matches!(
            discard_effort(&scratch.0, &proof(), LINE),
            Discard::Done
        ));
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("meta")).expect("published"),
            old.replace(ROWS, "")
        );
        assert_eq!(journal(&scratch), format!("{STAMPED_LINE}\n"));
        assert!(matches!(
            discard_effort(&scratch.0, &proof(), LINE),
            Discard::Moved
        ));
        assert_eq!(
            journal(&scratch),
            format!("{STAMPED_LINE}\n"),
            "a stale retry writes nothing"
        );
    }

    #[test]
    fn effort_resume_owned_discard_guard_misses_write_zero_meta_and_journal() {
        let old = original();
        let cases = [
            old.replace(SID, NEW),
            old.replace("seat.main=lead", "seat.main=successor"),
            old.replace("agent_bin.main=claude", "agent_bin.main=codex"),
            old.replace("launch_id.main=tok-1", "launch_id.main=tok-2"),
            format!("{old}launch_id.main=tok-1\n"),
            format!("{old}session_id={SID}\n"),
            old.replace("effort.main=old", "effort.main=changed"),
            old.replace(
                ROWS,
                "effort.main=duplicate\r\neffort.main\neffort.main=old\n",
            ),
            old.replace("seat.main=lead\n", ""),
        ];
        for (index, current) in cases.iter().enumerate() {
            let scratch = fixture(&format!("effp2-moved-{index}"), current);
            std::fs::write(scratch.0.join("events.jsonl"), "prior bytes\n")
                .expect("journal fixture");
            assert!(
                matches!(discard_effort(&scratch.0, &proof(), LINE), Discard::Moved),
                "guard case {index}"
            );
            assert_eq!(
                std::fs::read(scratch.0.join("meta")).expect("unchanged"),
                current.as_bytes()
            );
            assert_eq!(journal(&scratch), "prior bytes\n", "guard precedes append");
        }
    }

    #[test]
    fn effort_resume_append_failure_keeps_raw_override_and_names_failure() {
        let old = original();
        let scratch = fixture("effp2-append", &old);
        std::fs::create_dir(scratch.0.join("events.jsonl")).expect("unwritable journal node");
        assert!(
            matches!(discard_effort(&scratch.0, &proof(), LINE), Discard::NotJournaled(why) if !why.is_empty())
        );
        assert_eq!(
            std::fs::read(scratch.0.join("meta")).expect("unchanged"),
            old.as_bytes()
        );
    }

    #[test]
    fn effort_resume_owned_discard_can_recover_non_utf8_raw_claims() {
        let scratch = fixture("effp2-raw-encoding", &original());
        let mut bytes = original().replace(ROWS, "").into_bytes();
        bytes.extend_from_slice(b"effort.main=\xff\n");
        std::fs::write(scratch.0.join("meta"), &bytes).expect("non-UTF8 effort fixture");
        let mut proof = proof();
        proof.rows = vec![b"effort.main=\xff".to_vec()];
        assert!(matches!(
            discard_effort(&scratch.0, &proof, LINE),
            Discard::Done
        ));
        assert_eq!(
            std::fs::read(scratch.0.join("meta")).expect("published"),
            original().replace(ROWS, "").as_bytes()
        );
        assert_eq!(journal(&scratch), format!("{STAMPED_LINE}\n"));
    }

    #[test]
    fn effort_resume_fallback_journals_discard_and_replaces_conversation_and_rows_together() {
        let scratch = fixture("effp2-fallback", &original());
        let (result, discarded) = fallback(&scratch, &proof(), CONV);
        assert!(result.is_ok());
        assert!(matches!(discarded, Discard::Done));
        let next = std::fs::read_to_string(scratch.0.join("meta")).expect("published");
        assert!(next.contains(&format!("harness_session.main={NEW}\n")));
        assert!(next.contains(&format!("harness_session_prior.main=claude:{CONV}\n")));
        assert!(
            !next
                .lines()
                .any(|line| line.split('=').next() == Some("effort.main"))
        );
        assert!(next.contains("effort.spawned.0=foreign\n"));
        assert_eq!(journal(&scratch), format!("{STAMPED_LINE}\n"));
    }

    #[test]
    fn effort_resume_fallback_progresses_after_append_failure_but_keeps_override() {
        let scratch = fixture("effp2-fallback-append", &original());
        std::fs::create_dir(scratch.0.join("events.jsonl")).expect("append failure");
        let (result, discarded) = fallback(&scratch, &proof(), CONV);
        assert!(result.is_ok());
        assert!(matches!(discarded, Discard::NotJournaled(_)));
        let next =
            std::fs::read_to_string(scratch.0.join("meta")).expect("fallback still published");
        assert!(next.contains(&format!("harness_session.main={NEW}\n")));
        assert!(
            next.contains(ROWS),
            "unrecorded discard never removes the override"
        );
    }

    #[test]
    fn effort_resume_fallback_guard_failure_and_effort_proof_failure_differ() {
        let old = original();
        let scratch = fixture("effp2-fallback-moved", &old);
        let (result, discarded) = fallback(&scratch, &proof(), NEW);
        assert!(result.is_err());
        assert!(matches!(discarded, Discard::Moved));
        assert_eq!(
            std::fs::read(scratch.0.join("meta")).expect("unchanged"),
            old.as_bytes()
        );
        assert!(!scratch.0.join("events.jsonl").exists());
        let mut stale = proof();
        stale.rows = vec![b"effort.main=stale".to_vec()];
        let (result, discarded) = fallback(&scratch, &stale, CONV);
        assert!(result.is_ok());
        assert!(matches!(discarded, Discard::Moved));
        let next = std::fs::read_to_string(scratch.0.join("meta")).expect("ordinary fallback");
        assert!(next.contains(&format!("harness_session.main={NEW}\n")));
        assert!(next.contains(ROWS));
        assert!(!scratch.0.join("events.jsonl").exists());
    }

    #[test]
    fn effort_resume_publication_error_distinguishes_visibility_from_durability() {
        let pre = RewriteError::NotWritten(std::io::Error::other("pre-rename"));
        let post = RewriteError::Unknown(std::io::Error::other("post-rename"));
        assert!(
            matches!(discard_error(&pre), Discard::NotPublished(why) if why.contains("pre-rename"))
        );
        assert!(
            matches!(discard_error(&post), Discard::Unsynced(why) if why.contains("post-rename"))
        );
        assert_eq!(
            post.cause().to_string(),
            "post-rename",
            "borrow preserves the fallback error"
        );
    }

    #[test]
    fn effort_resume_reseat_fresh_and_carried_drop_all_old_scope_rows() {
        use super::super::{Conversation, SeatMove, reseated};
        for conversation in [
            Conversation::Fresh {
                id: NEW,
                capture_floor: 1_700_000_010,
            },
            Conversation::Carried {
                config_home: "/selected",
                config_home_base: None,
            },
        ] {
            let result = reseated(
                &original(),
                "main",
                &SeatMove {
                    tier: None,
                    profile: "custom",
                    binary: "claude",
                    launch_id: "tok-2",
                    orchestrator_continuation: false,
                    conversation,
                    pair: None,
                },
            );
            assert!(
                !result
                    .lines()
                    .any(|line| line.split('=').next() == Some("effort.main")),
                "{result}"
            );
            assert!(result.contains("effort.spawned.0=foreign\n"));
            assert!(result.contains("goal=keep me\n"));
        }
    }
}
#[test]
fn the_dispatcher_proof_needs_role_overlay_main_slot_pane_and_one_launch_id() {
    use super::dispatcher_proof;
    let root = std::path::Path::new("/state");
    let seat = "meta_agent=true\nlocal_config=/state/orchestrator.config\nmain_pane=%7\nseat.main=boss\nprofile.main=p\nlaunch_id.main=tok\n";
    // Kept braced as it was before the move to this file; rustfmt would drop them.
    #[rustfmt::skip]
    let ok = |text: &str, slot, agent, pane| {
        dispatcher_proof(text.as_bytes(), root, slot, agent, pane)
    };
    assert_eq!(ok(seat, "main", "boss", Some("%7")), Ok(()));
    // Another agent in the main slot, a second main row and a lossy file
    // all fail the same proof.
    for (text, agent, why) in [
        (seat.to_owned(), "worker", "records as main"),
        (
            format!("{seat}seat.main=other\n"),
            "boss",
            "records as main",
        ),
    ] {
        let got = ok(&text, "main", agent, Some("%7"));
        assert!(got.is_err_and(|got| got.contains(why)), "{text:?} {agent}");
    }
    let mut lossy = seat.as_bytes().to_vec();
    lossy.extend_from_slice(b"goal=\xff\n");
    let got = dispatcher_proof(&lossy, root, "main", "boss", Some("%7"));
    assert!(got.is_err_and(|got| got.contains("UTF-8")));
    // The role and the seat overlay, the main slot, the recorded pane and
    // one launch id: each alone is missing in one of these.
    for (changed, slot, pane, why) in [
        (
            seat.replace("meta_agent=true\n", ""),
            "main",
            "%7",
            "is not an orchestrator",
        ),
        (
            seat.replace("meta_agent=true\n", "meta_agent=true\nmeta_agent=true\n"),
            "main",
            "%7",
            "is not an orchestrator",
        ),
        (
            seat.replace("/state/", "/elsewhere/"),
            "main",
            "%7",
            "without the seat overlay",
        ),
        (seat.to_owned(), "worker.0", "%7", "main seat"),
        (seat.to_owned(), "", "%7", "main seat"),
        (seat.to_owned(), "main", "%8", "recorded main pane"),
        (
            seat.replace("main_pane=%7\n", ""),
            "main",
            "%7",
            "recorded main pane",
        ),
        (
            seat.replace("main_pane=%7\n", "main_pane=\n"),
            "main",
            "",
            "recorded main pane",
        ),
        (
            seat.replace("main_pane=%7\n", "main_pane=%7\nmain_pane=%7\n"),
            "main",
            "%7",
            "recorded main pane",
        ),
        (
            seat.replace("launch_id.main=tok\n", ""),
            "main",
            "%7",
            "launch id",
        ),
        (
            seat.replace("launch_id.main=tok\n", "launch_id.main=\n"),
            "main",
            "%7",
            "launch id",
        ),
        (
            seat.replace(
                "launch_id.main=tok\n",
                "launch_id.main=a\nlaunch_id.main=b\n",
            ),
            "main",
            "%7",
            "launch id",
        ),
    ] {
        let got = ok(&changed, slot, "boss", Some(pane));
        assert!(
            got.is_err_and(|got| got.contains(why)),
            "{changed:?} {slot} {pane}: want {why}"
        );
    }
    assert!(ok(seat, "main", "boss", None).is_err());
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture builds and inspects a real session directory"
)]
fn set_context_writes_only_for_the_launch_that_owns_the_seat() {
    use super::set_context;
    let dir = std::env::temp_dir().join(format!("ae-meta-ctx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base =
        "seat.main=lead\nprofile.main=p\nlaunch_id.main=L1\nseat.worker.0=co\nprofile.worker.0=p\n";
    let read = || std::fs::read_to_string(dir.join("meta")).unwrap();
    let put = |extra: &str| std::fs::write(dir.join("meta"), format!("{base}{extra}")).unwrap();
    put("");
    assert!(set_context(&dir, "main", "L1", Some(1)).unwrap());
    assert_eq!(read(), format!("{base}context.main=1\n"));
    // The same claim again is no write at all.
    let before = std::fs::metadata(dir.join("meta"))
        .unwrap()
        .modified()
        .unwrap();
    assert!(set_context(&dir, "main", "L1", Some(1)).unwrap());
    assert_eq!(
        std::fs::metadata(dir.join("meta"))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
    // A newer number replaces it; a repeated claim collapses to one.
    assert!(set_context(&dir, "main", "L1", Some(2)).unwrap());
    assert_eq!(read(), format!("{base}context.main=2\n"));
    put("context.main=1\ncontext.main=1\n");
    assert!(set_context(&dir, "main", "L1", Some(1)).unwrap());
    assert_eq!(read(), format!("{base}context.main=1\n"));
    // Clearing takes every claim, and only that seat's.
    put("context.main=1\ncontext.main=1\ncontext.worker.0=1\n");
    assert!(set_context(&dir, "main", "L1", None).unwrap());
    assert_eq!(read(), format!("{base}context.worker.0=1\n"));
    // Another launch, no launch id, or a slot nobody sits in: nothing moves.
    for (slot, launch) in [
        ("main", "L0"),
        ("main", ""),
        ("ghost", "L1"),
        ("worker.0", "L1"),
    ] {
        put("context.main=1\ncontext.ghost=1\ncontext.worker.0=1\n");
        let was = read();
        assert!(
            !set_context(&dir, slot, launch, None).unwrap(),
            "{slot} {launch:?}"
        );
        assert!(!set_context(&dir, slot, launch, Some(1)).unwrap());
        assert_eq!(read(), was);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture builds and inspects a real session directory"
)]
fn set_version_writes_one_row_only_for_the_launch_that_owns_the_seat() {
    use super::set_version;
    use crate::toolversion::{Seen, Why};
    let dir = std::env::temp_dir().join(format!("ae-meta-ver-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base =
        "seat.main=lead\nprofile.main=p\nlaunch_id.main=L1\nseat.worker.0=co\nprofile.worker.0=p\n";
    let read = || std::fs::read_to_string(dir.join("meta")).unwrap();
    let put = |extra: &str| std::fs::write(dir.join("meta"), format!("{base}{extra}")).unwrap();
    let release = Seen::Release("2.1.330".to_owned());
    put("");
    assert!(set_version(&dir, "main", "L1", Some(&release), None, None).unwrap());
    assert_eq!(read(), format!("{base}version.main=2.1.330\n"));
    // The same claim again is no write at all.
    let before = std::fs::metadata(dir.join("meta"))
        .unwrap()
        .modified()
        .unwrap();
    assert!(set_version(&dir, "main", "L1", Some(&release), None, None).unwrap());
    assert_eq!(
        std::fs::metadata(dir.join("meta"))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
    // A later start replaces it, and a repeated claim collapses to one.
    let unknown = Seen::Unknown(Why::Timeout);
    assert!(set_version(&dir, "main", "L1", Some(&unknown), None, None).unwrap());
    assert_eq!(read(), format!("{base}version.main=unknown timeout\n"));
    put("version.main=1.0\nversion.main=2.0\nversion.worker.0=9.9\n");
    assert!(set_version(&dir, "main", "L1", Some(&release), None, None).unwrap());
    assert_eq!(
        read(),
        format!("{base}version.worker.0=9.9\nversion.main=2.1.330\n")
    );
    // `None` clears every claim of that seat, and only that seat's.
    put("version.main=1.0\nversion.main=2.0\nversion.worker.0=9.9\n");
    assert!(set_version(&dir, "main", "L1", None, None, None).unwrap());
    assert_eq!(read(), format!("{base}version.worker.0=9.9\n"));
    // Another launch, no launch id, or a slot nobody sits in: nothing moves.
    for (slot, launch) in [
        ("main", "L0"),
        ("main", ""),
        ("ghost", "L1"),
        ("worker.0", "L1"),
    ] {
        put("version.main=1.0\nversion.ghost=1.0\nversion.worker.0=1.0\n");
        let was = read();
        let wrote = set_version(&dir, slot, launch, Some(&release), None, None).unwrap();
        let cleared = set_version(&dir, slot, launch, None, None, None).unwrap();
        // `worker.0` sits in the roster but its launch id is not "L1".
        assert!(!wrote && !cleared, "{slot} {launch:?}");
        assert_eq!(read(), was);
    }
    // A launch id recorded for a slot the roster does not seat owns nothing:
    // the roster guard stands on its own, never leaning on the launch row.
    put("launch_id.ghost=L1\nversion.ghost=1.0\n");
    let was = read();
    assert!(!set_version(&dir, "ghost", "L1", Some(&release), None, None).unwrap());
    assert!(!set_version(&dir, "ghost", "L1", None, None, None).unwrap());
    assert_eq!(read(), was);
    // An EMPTY recorded launch id equals an empty claim and still owns nothing.
    std::fs::write(
        dir.join("meta"),
        "seat.main=lead\nprofile.main=p\nlaunch_id.main=\nversion.main=1.0\n",
    )
    .unwrap();
    let was = read();
    assert!(!set_version(&dir, "main", "", Some(&release), None, None).unwrap());
    assert!(!set_version(&dir, "main", "", None, None, None).unwrap());
    assert_eq!(read(), was);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture builds and inspects a real session directory"
)]
fn set_version_writes_the_release_and_its_start_as_one_identity() {
    use super::{ProvenStart, Rows, VersionProof, set_version, tool_version, version_proof};
    use crate::toolversion::{Seen, Why};
    let dir = std::env::temp_dir().join(format!("ae-meta-verstart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = "seat.main=lead\nprofile.main=p\nlaunch_id.main=L1\n";
    let read = || std::fs::read(dir.join("meta")).unwrap();
    std::fs::write(dir.join("meta"), base).unwrap();
    let release = Seen::Release("0.174.0".to_owned());
    let start = "main:L1:4242:SatDec5064616202";
    assert!(set_version(&dir, "main", "L1", Some(&release), Some(start), None).unwrap());
    assert_eq!(
        String::from_utf8(read()).unwrap(),
        format!("{base}version.main=0.174.0\nversion_start.main={start}\n")
    );
    assert_eq!(
        version_proof(&read(), "main"),
        Rows::Valid(VersionProof {
            seen: release.clone(),
            start: ProvenStart {
                launch_id: "L1".to_owned(),
                pid: 4242,
                identity: "SatDec5064616202".to_owned(),
            },
        })
    );
    // A later start with no proof replaces BOTH rows: its release stands
    // alone, and no start of the earlier one survives beside it.
    let unknown = Seen::Unknown(Why::Timeout);
    assert!(set_version(&dir, "main", "L1", Some(&unknown), None, None).unwrap());
    assert_eq!(
        String::from_utf8(read()).unwrap(),
        format!("{base}version.main=unknown timeout\n")
    );
    assert_eq!(tool_version(&read(), "main"), Rows::Valid(unknown));
    assert_eq!(version_proof(&read(), "main"), Rows::Damaged("partial"));
    // A start that clears takes the start row too, even with no release row.
    std::fs::write(
        dir.join("meta"),
        format!("{base}version_start.main={start}\n"),
    )
    .unwrap();
    assert!(set_version(&dir, "main", "L1", None, Some(start), None).unwrap());
    assert_eq!(String::from_utf8(read()).unwrap(), base);
    // Another launch moves neither row.
    let both = format!("{base}version.main=0.174.0\nversion_start.main={start}\n");
    std::fs::write(dir.join("meta"), &both).unwrap();
    assert!(!set_version(&dir, "main", "L0", None, None, None).unwrap());
    assert_eq!(String::from_utf8(read()).unwrap(), both);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_steer_start_is_one_whole_row_of_a_release_and_this_slots_start() {
    use super::{Meta, Rows, steer_start};
    let read = |rows: &str| steer_start(rows.as_bytes(), "main");
    let ok = "steer_start.main=0.177.4 main:tok-1:4242:Mon15Dec0800002026\n";
    assert!(matches!(
        read(ok),
        Rows::Valid(steer) if steer.release == "0.177.4"
            && steer.start.launch_id == "tok-1"
            && steer.start.pid == 4242
            && steer.start.identity == "Mon15Dec0800002026"
    ));
    assert!(
        Meta::parse(ok).anomalies().is_empty(),
        "the start row is a known key"
    );
    assert_eq!(read(""), Rows::Absent);
    assert_eq!(read("steer_off.main=config\n"), Rows::Absent);
    assert_eq!(read(&format!("{ok}{ok}")), Rows::Damaged("duplicate"));
    for row in [
        "steer_start.main\n",
        "steer_start.main=\n",
        "steer_start.main=0.177.4\n",
        "steer_start.main= main:tok-1:4242:A\n",
        "steer_start.main=v0.177.4 main:tok-1:4242:A\n",
        "steer_start.main=0.177.4 worker.0:tok-1:4242:A\n",
        "steer_start.main=0.177.4 main:tok-1:0:A\n",
        "steer_start.main=0.177.4 main:tok-1:4242:\n",
        "steer_start.main=0.177.4 main:tok-1:4242:A-B\n",
        "steer_start.main=0.177.4  main:tok-1:4242:A\n",
    ] {
        assert_eq!(read(row), Rows::Damaged("invalid"), "{row:?}");
    }
    assert_eq!(
        steer_start(ok.as_bytes(), "worker.0"),
        Rows::Absent,
        "another slot's row is not this slot's"
    );
}

#[test]
fn a_steer_off_record_is_a_reason_word_and_the_whole_start_that_wrote_it() {
    use super::{Rows, steer_off};
    let read = |rows: &str| steer_off(rows.as_bytes(), "main");
    let word = "steer_off.main=keymap\n";
    let start = "steer_off_start.main=main:tok-1:4242:Mon15Dec0800002026\n";
    assert!(matches!(
        read(&format!("{word}{start}")),
        Rows::Valid(off) if off.word == "keymap"
            && off.start.launch_id == "tok-1"
            && off.start.pid == 4242
            && off.start.identity == "Mon15Dec0800002026"
    ));
    assert_eq!(read(""), Rows::Absent);
    assert_eq!(read(word), Rows::Damaged("partial"), "an older ae's record");
    assert_eq!(read(start), Rows::Damaged("partial"));
    for twice in [
        format!("{word}{word}{start}"),
        format!("{word}{start}{start}"),
    ] {
        assert_eq!(read(&twice), Rows::Damaged("duplicate"), "{twice:?}");
    }
    for rows in [
        format!("steer_off.main=\n{start}"),
        format!("steer_off.main=Keymap\n{start}"),
        format!("steer_off.main=key map\n{start}"),
        format!("{word}steer_off_start.main=\n"),
        format!("{word}steer_off_start.main=tok-1\n"),
        format!("{word}steer_off_start.main=worker.0:tok-1:4242:A\n"),
        format!("{word}steer_off_start.main=main:tok-1:0:A\n"),
    ] {
        assert_eq!(read(&rows), Rows::Damaged("invalid"), "{rows:?}");
    }
}

#[test]
fn a_version_proof_is_both_rows_whole_and_anything_else_proves_nothing() {
    use super::{Meta, Rows, version_proof};
    let proof = |rows: &str| version_proof(rows.as_bytes(), "worker.1");
    let ok = "version.worker.1=0.174.0\nversion_start.worker.1=worker.1:L-1:77:Sat5Dec\n";
    assert!(matches!(proof(ok), Rows::Valid(p) if p.start.pid == 77 && p.start.launch_id == "L-1"));
    assert_eq!(
        Meta::parse(ok).version_proof("worker.1"),
        proof(ok),
        "the parsed accessor reads the same rows"
    );
    assert!(
        Meta::parse(ok).anomalies().is_empty(),
        "the start row is a known key"
    );
    assert_eq!(proof(""), Rows::Absent);
    assert_eq!(
        proof("version.worker.1=0.174.0\n"),
        Rows::Damaged("partial")
    );
    assert_eq!(
        proof("version_start.worker.1=worker.1:L:7:A\n"),
        Rows::Damaged("partial")
    );
    assert_eq!(
        proof(&format!("{ok}version_start.worker.1=worker.1:L:7:A\n")),
        Rows::Damaged("duplicate")
    );
    for start in [
        "worker.2:L:7:A",
        "worker.1:L:0:A",
        "worker.1:L:x7:A",
        "worker.1:L:4294967296:A",
        "worker.1:L:12345678901:A",
        // u32 parses both: only the start reader's own shape refuses them.
        "worker.1:L:00000000001:A",
        "worker.1:L:+7:A",
        "worker.1:L::A",
        "worker.1::7:A",
        "worker.1:L:7:",
        "worker.1:L:7:Sat 5",
        "worker.1:L:7",
        "worker.1:7:A",
    ] {
        assert_eq!(
            proof(&format!(
                "version.worker.1=0.174.0\nversion_start.worker.1={start}\n"
            )),
            Rows::Damaged("invalid"),
            "{start}"
        );
    }
    assert_eq!(
        proof("version.worker.1=garbage\nversion_start.worker.1=worker.1:L:7:A\n"),
        Rows::Damaged("invalid")
    );
}

#[test]
fn a_version_row_is_one_release_or_one_unknown_and_anything_else_is_damage() {
    use super::{Rows, tool_version};
    use crate::toolversion::{Seen, Why};
    let read = |rows: &str| tool_version(rows.as_bytes(), "main");
    assert_eq!(read(""), Rows::Absent);
    assert_eq!(read("version.worker.0=1.0\n"), Rows::Absent);
    assert_eq!(
        read("version.main=2.1.330\n"),
        Rows::Valid(Seen::Release("2.1.330".to_owned()))
    );
    assert_eq!(
        read("seat.main=lead\nversion.main=unknown absent\n"),
        Rows::Valid(Seen::Unknown(Why::Absent))
    );
    for (rows, why) in [
        ("version.main=2.1.330\nversion.main=2.1.330\n", "duplicate"),
        ("version.main=2.1.330\nversion.main\n", "duplicate"),
        ("version.main\n", "invalid"),
        ("version.main=\n", "invalid"),
        ("version.main=guess\n", "invalid"),
        ("version.main=unknown\n", "invalid"),
        ("version.main=unknown nonsense\n", "invalid"),
        ("version.main=claude 2.1.330\n", "invalid"),
        ("version.main=2.1.330\r\n", "invalid"),
        ("version.main=2.1\u{7}\n", "invalid"),
    ] {
        assert_eq!(read(rows), Rows::Damaged(why), "{rows:?}");
    }
    // The parsed document keeps the same verdict, through the same reader.
    let parsed = Meta::parse("seat.main=lead\nprofile.main=p\nversion.main=1.2.3\n");
    assert_eq!(
        parsed.tool_version("main"),
        Rows::Valid(Seen::Release("1.2.3".to_owned()))
    );
    assert_eq!(parsed.tool_version("worker.0"), Rows::Absent);
}

/// A version row is a known family: the parse never calls it an `UnknownKey`,
/// healthy or damaged (the generic duplicate and malformed-line anomalies
/// still apply to a repeated key or a bare claim; `tool_version` judges the
/// value). A healthy row adds no anomaly at all.
#[test]
fn a_version_row_is_a_known_key_and_never_a_parse_anomaly() {
    for rows in [
        "version.main=2.1.330\n",
        "version.main=unknown timeout\nversion.worker.0=0.171.0\n",
    ] {
        let meta = Meta::parse(&format!("seat.main=lead\nprofile.main=p\n{rows}"));
        assert!(
            meta.anomalies().is_empty(),
            "{rows:?}: {:?}",
            meta.anomalies()
        );
    }
    let damaged = "version.main=guess\nversion.main=2.1.330\nversion.main\n";
    let meta = Meta::parse(&format!("seat.main=lead\nprofile.main=p\n{damaged}"));
    assert!(
        !meta
            .anomalies()
            .iter()
            .any(|anomaly| matches!(anomaly, Anomaly::UnknownKey { .. })),
        "{:?}",
        meta.anomalies()
    );
}

#[test]
fn set_version_writes_one_steer_row_and_takes_both_back() {
    use super::{SteerRow, set_version};
    use crate::toolversion::Seen;
    let dir = std::env::temp_dir().join(format!("ae-meta-steer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = "seat.main=lead\nprofile.main=p\nlaunch_id.main=L1\nseat.worker.0=co\nprofile.worker.0=p\nlaunch_id.worker.0=L1\n";
    let read = || std::fs::read_to_string(dir.join("meta")).unwrap();
    let put = |extra: &str| std::fs::write(dir.join("meta"), format!("{base}{extra}")).unwrap();
    let release = Seen::Release("0.177.4".to_owned());
    let start = "0.177.4 main:L1:42:Mon1Dec";
    put("");
    assert!(
        set_version(
            &dir,
            "main",
            "L1",
            Some(&release),
            None,
            Some(SteerRow::Start(start))
        )
        .unwrap()
    );
    assert_eq!(
        read(),
        format!("{base}version.main=0.177.4\nsteer_start.main={start}\nsteer_check.main=2\n")
    );
    // An off record replaces a start record: never both.
    assert!(
        set_version(
            &dir,
            "main",
            "L1",
            Some(&release),
            None,
            Some(SteerRow::Off("keymap", Some("main:L1:42:Mon1Dec")))
        )
        .unwrap()
    );
    assert_eq!(
        read(),
        format!(
            "{base}version.main=0.177.4\nsteer_off.main=keymap\nsteer_off_start.main=main:L1:42:Mon1Dec\n"
        )
    );
    // A start that could not be named leaves the word alone, and no older start.
    let unnamed = Some(SteerRow::Off("version", None));
    assert!(set_version(&dir, "main", "L1", Some(&release), None, unnamed).unwrap());
    assert_eq!(
        read(),
        format!("{base}version.main=0.177.4\nsteer_off.main=version\n")
    );
    // No steer takes both rows of that seat back, and only that seat's.
    put(
        "steer_start.main=x\nsteer_check.main=1\nsteer_off.main=y\nsteer_off_start.main=z\nsteer_off.worker.0=title\n",
    );
    assert!(set_version(&dir, "main", "L1", None, None, None).unwrap());
    assert_eq!(read(), format!("{base}steer_off.worker.0=title\n"));
    // A bare claim counts for the readers, so a new record takes it back too.
    for bare in [
        "steer_check.main\r\n",
        "steer_check.main\n",
        "steer_start.main\r\n",
        "steer_off.main\r\n",
        "steer_off_start.main\n",
    ] {
        put(bare);
        let steer = Some(SteerRow::Start(start));
        assert!(set_version(&dir, "main", "L1", Some(&release), None, steer).unwrap());
        assert_eq!(
            read(),
            format!("{base}version.main=0.177.4\nsteer_start.main={start}\nsteer_check.main=2\n"),
            "{bare:?}"
        );
        assert!(super::steer_checked(read().as_bytes(), "main"), "{bare:?}");
        put(bare);
        assert!(super::steer_claimed(read().as_bytes(), "main"), "{bare:?}");
        assert!(set_version(&dir, "main", "L1", None, None, None).unwrap());
        assert_eq!(read(), base, "{bare:?}");
    }
    // Another launch writes and clears nothing.
    put("steer_off.main=title\n");
    let was = read();
    assert!(
        !set_version(
            &dir,
            "main",
            "L0",
            Some(&release),
            None,
            Some(SteerRow::Start(start))
        )
        .unwrap()
    );
    assert!(!set_version(&dir, "main", "L0", None, None, None).unwrap());
    assert_eq!(read(), was);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_steer_row_is_a_known_key_and_a_reseat_takes_it_back() {
    for rows in [
        "steer_start.main=0.177.4 main:L1:42:Mon1Dec\nsteer_check.main=2\n",
        "steer_off.main=config\nsteer_off_start.main=main:L1:42:Mon1Dec\n",
    ] {
        let meta = Meta::parse(&format!("seat.main=lead\nprofile.main=p\n{rows}"));
        assert!(
            meta.anomalies().is_empty(),
            "{rows:?}: {:?}",
            meta.anomalies()
        );
        // The record belongs to the harness that LEFT.
        let before = format!("{}{rows}steer_off.spawned.0=title\n", seated());
        let moved = super::reseated(&before, "main", &moving_to("cc-work", "claude", "x"));
        assert!(!super::steer_claimed(moved.as_bytes(), "main"), "{moved}");
        assert!(moved.contains("steer_off.spawned.0=title\n"), "{moved}");
    }
}

/// A bare claim is a malformed line, and it still counts for the readers of the
/// steer record: a reseat takes it back like a whole row.
#[test]
fn a_reseat_takes_a_bare_steer_claim_back() {
    for bare in [
        "steer_start.main",
        "steer_check.main",
        "steer_off.main",
        "steer_off_start.main",
    ] {
        for end in ["\n", "\r\n"] {
            let before = format!("{}{bare}{end}steer_off.spawned.0=title\n", seated());
            assert!(super::steer_claimed(before.as_bytes(), "main"), "SETUP");
            let moved = super::reseated(&before, "main", &moving_to("cc-work", "claude", "x"));
            assert!(!super::steer_claimed(moved.as_bytes(), "main"), "{moved}");
            assert!(moved.contains("steer_off.spawned.0=title\n"), "{moved}");
        }
    }
}

#[test]
fn a_context_stamp_is_one_positive_number_on_a_roster_slot() {
    use super::ContextStamp;
    let roster = "seat.main=lead\nprofile.main=p\nseat.worker.0=co\nprofile.worker.0=p\n";
    let stamp =
        |rows: &str, slot: &str| Meta::parse(&format!("{roster}{rows}")).context_stamp(slot);
    assert_eq!(stamp("context.main=1\n", "main"), ContextStamp::Valid(1));
    assert_eq!(stamp("context.main=2\n", "main"), ContextStamp::Valid(2));
    assert_eq!(stamp("", "main"), ContextStamp::Absent);
    assert_eq!(stamp("context.main=1\n", "worker.0"), ContextStamp::Absent);
    for bad in [
        "0",
        "",
        "bogus",
        "+1",
        "-1",
        "1 ",
        "4294967296",
        "0x1",
        "01.0",
    ] {
        assert_eq!(
            stamp(&format!("context.main={bad}\n"), "main"),
            ContextStamp::Invalid,
            "{bad:?}"
        );
    }
    // A repeated key says nothing, whatever the repeats agree on.
    assert_eq!(
        stamp("context.main=1\ncontext.main=1\n", "main"),
        ContextStamp::Invalid
    );
    assert_eq!(
        stamp("context.main=1\ncontext.main=1\ncontext.main=1\n", "main"),
        ContextStamp::Invalid
    );
    // A bare claim spoils the stamp whichever side of a valid row it sits on,
    // and it keeps its malformed-line anomaly.
    for rows in [
        "context.main\ncontext.main=1\n",
        "context.main=1\ncontext.main\n",
    ] {
        let parsed = Meta::parse(&format!("{roster}{rows}"));
        assert_eq!(
            parsed.context_stamp("main"),
            ContextStamp::Invalid,
            "{rows:?}"
        );
        assert!(
            parsed
                .anomalies()
                .iter()
                .any(|a| matches!(a, Anomaly::MalformedLine { .. })),
            "{rows:?}"
        );
    }
    assert_eq!(
        Meta::parse(&format!("{roster}context.main\n")).context_stamp("main"),
        ContextStamp::Invalid
    );
    // A row for no roster slot reads as nothing, and the row is no anomaly.
    assert_eq!(stamp("context.ghost=1\n", "ghost"), ContextStamp::Absent);
    assert!(
        !Meta::parse(&format!("{roster}context.main=1\n"))
            .anomalies()
            .iter()
            .any(|a| matches!(a, Anomaly::UnknownKey { key, .. } if key.starts_with("context.")))
    );
}

#[test]
fn both_session_id_readers_take_the_row_the_same_way() {
    let dir = std::env::temp_dir().join(format!("ae-meta-sid-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let upper = "0199C0DE-1111-4890-ABCD-EF0123456789";
    for (rows, want) in [
        (format!("session_id={upper}\n"), upper.to_ascii_lowercase()),
        (
            format!("session_id={upper}\nsession_id={upper}\n"),
            String::new(),
        ),
        ("session_id=bogus\n".to_owned(), String::new()),
    ] {
        std::fs::write(crate::store::open(&dir).meta_path(), &rows).unwrap();
        assert_eq!(super::session_id_in(&dir), want, "{rows}");
        let parsed = super::Meta::parse(&rows);
        assert_eq!(parsed.session_id().unwrap_or_default(), want, "{rows}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_prior_row_is_the_parsers_own_and_a_duplicate_reads_as_none() {
    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const CURRENT: &str = "aabbccdd-1122-4333-8444-5566778899aa";
    // The family is the parser's own: NO anomaly, so it can never doubt the
    // roster (which would refuse every resume) nor read as an unknown key.
    let meta = super::Meta::parse(&format!(
        "seat.main=lead\nagent_bin.main=claude\nharness_session.main={CURRENT}\n\
         harness_session_prior.main={A},{B}\n"
    ));
    assert!(meta.anomalies().is_empty(), "{:?}", meta.anomalies());
    assert_eq!(meta.harness_session_prior("main"), [A, B]);
    assert_eq!(meta.harness_session_prior("other"), Vec::<&str>::new());
    // The prior row never disturbs the CURRENT id's classification.
    assert_eq!(meta.roster()[0].harness_session.as_deref(), Some(CURRENT));

    // A key named twice says nothing: neither occurrence is a predecessor,
    // and the roster is still not in doubt.
    let duplicated = super::Meta::parse(&format!(
        "harness_session_prior.main={A}\nharness_session_prior.main={B}\n"
    ));
    assert!(duplicated.harness_session_prior("main").is_empty());
    assert!(
        !duplicated
            .anomalies()
            .iter()
            .any(crate::roster::roster_doubting)
    );
}

#[test]
fn a_prior_append_is_grammar_checked_capped_and_oldest_first() {
    const FOUR: [&str; 4] = [
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
        "33333333-3333-4333-8333-333333333333",
        "44444444-4444-4444-8444-444444444444",
    ];
    const FIFTH: &str = "55555555-5555-4555-8555-555555555555";
    // The 5th append evicts the OLDEST; order stays oldest first.
    assert_eq!(
        super::prior_with(&FOUR, FIFTH, "").as_deref(),
        Some(
            "22222222-2222-4222-8222-222222222222,33333333-3333-4333-8333-333333333333,\
             44444444-4444-4444-8444-444444444444,55555555-5555-4555-8555-555555555555"
        )
    );
    // An unusable id is never appended; a malformed or over-cap list is
    // DROPPED, never carried and never a refusal.
    for id in [
        "pending",
        "",
        "ses_abc",
        "AAAA1111-1111-4111-8111-111111111111",
    ] {
        assert_eq!(super::prior_with(&FOUR, id, ""), None, "{id:?}");
    }
    assert_eq!(
        super::prior_with(&["not-a-uuid"], FIFTH, "").as_deref(),
        Some(FIFTH)
    );
    let over = [FOUR[0], FOUR[1], FOUR[2], FOUR[3], FIFTH];
    assert_eq!(super::prior_with(&over, FIFTH, "").as_deref(), Some(FIFTH));
}

#[test]
fn a_prior_element_says_which_tool_owns_the_conversation() {
    const ID: &str = "11111111-1111-4111-8111-111111111111";
    // TAGGED: the tool comes off the element and the conversation is what is
    // left, so a reader picks the store by the id's OWN tool.
    let element = format!("codex:{ID}");
    let tagged = super::prior_parts(&element).expect("a tagged element");
    assert_eq!((tagged.tool, tagged.id), (Some("codex"), ID));
    // LEGACY: no tag, and the id still reads. Naming the tool is the
    // chain's job, not this reader's.
    let legacy = super::prior_parts(ID).expect("a legacy element");
    assert_eq!((legacy.tool, legacy.id), (None, ID));
    // A wrapper binary is an ordinary tag: the grammar is a BASENAME, not a
    // list of the tools ae knows.
    let wrapper = format!("claude-work.1:{ID}");
    assert_eq!(
        super::prior_parts(&wrapper).map(|prior| prior.tool),
        Some(Some("claude-work.1"))
    );
    let over = "c".repeat(super::PRIOR_TOOL_MAX + 1);
    // The id grammar is LOWERCASE, and this id has letters to prove it.
    let upper = "AABBCCDD-1122-4333-8444-5566778899AA";
    for element in [
        String::new(),
        "codex:".to_owned(),
        format!(":{ID}"),
        // A tag that wants to be a path, whole and by one byte. No consumer
        // joins a tag onto anything, and none may become able to.
        format!("../..:{ID}"),
        format!("co/dex:{ID}"),
        format!("co dex:{ID}"),
        format!("cod\tex:{ID}"),
        // One tag, never two.
        format!("codex:claude:{ID}"),
        format!("codex:{upper}"),
        // A state is not a conversation.
        "codex:pending".to_owned(),
        format!("{over}:{ID}"),
    ] {
        assert_eq!(super::prior_parts(&element), None, "{element:?}");
    }
    let at_bound = "c".repeat(super::PRIOR_TOOL_MAX);
    assert!(super::prior_parts(&format!("{at_bound}:{ID}")).is_some());
}

#[test]
fn a_prior_append_tags_the_whole_row_with_the_tool_that_owns_it() {
    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const NEW: &str = "33333333-3333-4333-8333-333333333333";
    // ONE write settles the row: the appended id and every legacy element
    // beside it take the tool, so no reader meets a mixture to reason about.
    let settled = format!("codex:{A},codex:{NEW}");
    assert_eq!(
        super::prior_with(&[A], NEW, "codex").as_deref(),
        Some(settled.as_str())
    );
    // An element that already names its tool KEEPS it — that is the whole
    // point of the tag, and a reseat's row carries two tools at once.
    let kept = format!("claude:{A},codex:{NEW}");
    assert_eq!(
        super::prior_with(&[&format!("claude:{A}")], NEW, "codex").as_deref(),
        Some(kept.as_str())
    );
    // A tool that cannot BE a tag is not written as one: the row stays
    // legacy rather than becoming one this reader would drop whole.
    let legacy = format!("{A},{NEW}");
    for tool in ["", "co/dex"] {
        assert_eq!(
            super::prior_with(&[A], NEW, tool).as_deref(),
            Some(legacy.as_str()),
            "{tool:?}"
        );
    }
    // The cap counts ELEMENTS however they are spelled, and the oldest is
    // still the one evicted.
    let four = [A, B, NEW, "44444444-4444-4444-8444-444444444444"];
    let fifth = "55555555-5555-4555-8555-555555555555";
    let capped = format!("muse:{B},muse:{NEW},muse:{},muse:{fifth}", four[3]);
    assert_eq!(
        super::prior_with(&four, fifth, "muse").as_deref(),
        Some(capped.as_str())
    );
}

#[test]
fn tagging_an_existing_prior_row_adds_the_tool_and_destroys_nothing() {
    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    // The one thing it does: a legacy element gains the slot's tool, a
    // tagged one is left exactly as it is.
    let tagged = format!("codex:{A},claude:{B}");
    assert_eq!(
        super::priors_tagged(&[A, &format!("claude:{B}")], "codex").as_deref(),
        Some(tagged.as_str())
    );
    // NOTHING TO WRITE, every reason: no row, a row already fully tagged, a
    // slot whose binary cannot be a tag, a row this reader cannot judge,
    // and one over the cap. A damaged row is LEFT ALONE — a migration may
    // not destroy what it does not understand.
    let five = [A, A, A, A, A];
    assert_eq!(super::priors_tagged(&[], "codex"), None);
    assert_eq!(
        super::priors_tagged(&[&format!("codex:{A}")], "codex"),
        None
    );
    assert_eq!(super::priors_tagged(&[A], ""), None);
    assert_eq!(super::priors_tagged(&["not-a-uuid"], "codex"), None);
    assert_eq!(super::priors_tagged(&five, "codex"), None);
}

#[test]
fn opencode_predecessor_writer_round_trips_and_survives_mixed_bounded_appends() {
    const OC: &str = "ses_e7961d6d8ffe4C1tKWN8vrHCv1";
    const U: &str = "11111111-1111-4111-8111-111111111111";
    let oc = format!("opencode:{OC}");
    let first = super::prior_with(&[], OC, "opencode").expect("record OpenCode predecessor");
    assert_eq!(first, oc);
    let parsed = super::prior_parts(&first).expect("reader accepts writer bytes");
    assert_eq!((parsed.tool, parsed.id), (Some("opencode"), OC));
    let mixed = super::prior_with(&[&oc, U], U, "codex").expect("mixed row");
    assert_eq!(mixed, format!("{oc},codex:{U},codex:{U}"));
    let meta = super::Meta::parse(&format!("harness_session_prior.main={mixed}\n"));
    let raw = meta.harness_session_prior("main");
    assert_eq!(raw.len(), 3);
    assert!(raw.iter().all(|part| super::prior_parts(part).is_some()));
    let oldest = format!("claude:{U}");
    assert_eq!(
        super::prior_with(&[&oldest, &oc, U, U], U, "codex"),
        Some(format!("{oc},codex:{U},codex:{U},codex:{U}"))
    );
    assert_eq!(super::prior_with(&["damaged"], OC, "opencode"), Some(oc));
    for tool in ["", "codex", "opencode-wrapper", "/tmp/opencode"] {
        assert_eq!(super::prior_with(&[], OC, tool), None, "{tool:?}");
    }
}

/// The document a reseat moves: one fully-recorded seat beside a second
/// the move must not touch.
fn seated() -> String {
    "session=work\nseat.main=lead\nseat.spawned.0=scout\n\
     profile.main=fable5\nagent_bin.main=claude\nclient.main=cc-work\n\
     harness_session.main=11111111-1111-4111-8111-111111111111\n\
     launch_id.main=L-OLD\ncapture_floor.main=1000\nlaunch_time.main=1200\n\
     config_home.main=/home/x/.claude\nconfig_home_base.main=/home/x\n\
     observed_model.main=Opus 5\nobserved_model_pin.main=fable\n\
     profile.spawned.0=lunam\nagent_bin.spawned.0=codex\n\
     harness_session.spawned.0=99999999-9999-4999-8999-999999999999\n"
        .to_owned()
}

fn moving_to<'a>(profile: &'a str, binary: &'a str, id: &'a str) -> super::SeatMove<'a> {
    super::SeatMove {
        tier: None,
        profile,
        binary,
        launch_id: "L-NEW",
        orchestrator_continuation: false,
        conversation: super::Conversation::Fresh {
            id,
            capture_floor: 5000,
        },
        pair: None,
    }
}

/// The same move, but the conversation TRAVELLED: another account of the
/// same tool, reached by copying its files.
fn carrying<'a>(profile: &'a str, binary: &'a str, home: &'a str) -> super::SeatMove<'a> {
    super::SeatMove {
        tier: None,
        profile,
        binary,
        launch_id: "L-NEW",
        orchestrator_continuation: false,
        conversation: super::Conversation::Carried {
            config_home: home,
            config_home_base: None,
        },
        pair: None,
    }
}

#[test]
fn a_carried_main_move_keeps_both_store_rows_and_the_original_id_across_a_claim() {
    let before = format!("{}meta_agent=true\n", seated());
    let mut next = carrying("cc-work", "claude", "/path:with,delimiters");
    next.launch_id = "b72543cb-c102-45c6-a4f6-81950a066560";
    next.orchestrator_continuation = true;
    let dir = Scratch::new("carried-account");
    let moved = super::reseated(&before, "main", &next);
    std::fs::write(dir.0.join("meta"), &moved).expect("published seat");
    for (phase, step) in [
        (
            super::ContinuationPhase::Owed,
            super::ContinuationStep::Claim,
        ),
        (
            super::ContinuationPhase::Claimed,
            super::ContinuationStep::Reopen,
        ),
    ] {
        let text = super::read_bytes(&dir.0).expect("seat");
        let (row, copy) = super::continuation_record(&text).expect("current launch");
        assert_eq!(row.phase, phase);
        assert_eq!(
            copy,
            Some(super::ContinuationCopy {
                left: "fable5@cc-work".to_owned(),
                from: "/home/x/.claude".to_owned(),
                to: "/path:with,delimiters".to_owned(),
                conversation: "11111111-1111-4111-8111-111111111111".to_owned(),
            })
        );
        assert!(super::advance_reseat_continuation(&dir.0, &row, step).expect("transition"));
    }
    assert_eq!(
        super::read_bytes(&dir.0).expect("reopened"),
        moved.as_bytes(),
    );
}

#[test]
fn a_requested_move_binds_its_origin_to_the_launch_it_started() {
    const NEW: &str = "b72543cb-c102-45c6-a4f6-81950a066560";
    let before = format!(
        "{}meta_agent=true\nreseat_origin.main=requested:L-OLD\n",
        seated()
    );
    let mut move_to = carrying("cc-work", "claude", "/h/b");
    move_to.launch_id = NEW;
    move_to.orchestrator_continuation = true;
    let requested = super::reseated_from(&before, "main", &move_to, true);
    assert!(super::reseat_continuation(requested.as_bytes()).is_some());
    assert!(super::requested_continuation(requested.as_bytes(), NEW));
    // An automatic move of the same seat clears the row it does not own.
    let automatic = super::reseated(&requested, "main", &move_to);
    assert!(super::reseat_continuation(automatic.as_bytes()).is_some());
    assert!(!super::requested_continuation(automatic.as_bytes(), NEW));
    assert_eq!(
        crate::lifecycle::meta_value(automatic.as_bytes(), "reseat_origin.main"),
        ""
    );
    // Bound to the CURRENT launch, the role and the exact value.
    let row = |launch: &str, origin: &str, role: &str| {
        format!("{role}launch_id.main={launch}\nreseat_origin.main={origin}\n")
    };
    let role = "meta_agent=true\n";
    let origin = format!("requested:{NEW}");
    assert!(super::requested_continuation(
        row(NEW, &origin, role).as_bytes(),
        NEW
    ));
    assert!(!super::requested_continuation(
        row(NEW, &origin, "").as_bytes(),
        NEW
    ));
    let other = "requested:0f4f1a2b-3c4d-4e5f-8a9b-0c1d2e3f4a5b";
    assert!(!super::requested_continuation(
        row(NEW, other, role).as_bytes(),
        NEW
    ));
    let longer = format!("{origin}x");
    assert!(!super::requested_continuation(
        row(NEW, &longer, role).as_bytes(),
        NEW
    ));
    assert!(!super::requested_continuation(
        row("L-OLD", &origin, role).as_bytes(),
        NEW
    ));
    let twice = format!("{}reseat_origin.main={origin}\n", row(NEW, &origin, role));
    assert!(!super::requested_continuation(twice.as_bytes(), NEW));
}

#[test]
fn a_carried_conversation_keeps_its_id_its_floor_and_leaves_no_predecessor() {
    // The seat moved; the conversation did not. Nothing was abandoned, so
    // nothing may be recorded as abandoned — and the store rows go with the
    // conversation in this SAME document, because a published conversation
    // whose account no row names would resolve to the home it just left.
    let moved = super::reseated(&seated(), "main", &carrying("cc-work", "claude", "/h/b"));
    let value = |key: &str| crate::lifecycle::meta_value(moved.as_bytes(), key);
    assert_eq!(value("profile.main"), "cc-work");
    assert_eq!(value("agent_bin.main"), "claude");
    assert_eq!(
        value("harness_session.main"),
        "11111111-1111-4111-8111-111111111111",
        "the conversation the seat still holds is untouched"
    );
    assert_eq!(
        value("capture_floor.main"),
        "1000",
        "a retained exact conversation keeps the floor it was born under"
    );
    assert!(
        !moved.contains("harness_session_prior.main="),
        "nothing was abandoned:\n{moved}"
    );
    // The store rows moved TOGETHER: the target path, and the base row this
    // seat used to carry REMOVED, because an explicit store has none and a
    // stale base would pair this account with another one's HOME.
    assert_eq!(value("config_home.main"), "/h/b");
    assert!(
        !moved.contains("config_home_base.main="),
        "an explicit store has no base row:\n{moved}"
    );
    // An IMPLICIT target is one identity with the HOME that selected it,
    // and both of its rows are published in this same document.
    let implicit = super::SeatMove {
        tier: None,
        profile: "cc-work",
        binary: "claude",
        launch_id: "L-NEW",
        orchestrator_continuation: false,
        conversation: super::Conversation::Carried {
            config_home: "implicit:/h/b/.claude",
            config_home_base: Some("/h/b"),
        },
        pair: None,
    };
    let moved = super::reseated(&seated(), "main", &implicit);
    let value = |key: &str| crate::lifecycle::meta_value(moved.as_bytes(), key);
    assert_eq!(value("config_home.main"), "implicit:/h/b/.claude");
    assert_eq!(value("config_home_base.main"), "/h/b");
    // Everything a move always did to the seat's identity still happens.
    assert_eq!(value("launch_id.main"), "L-NEW");
    for gone in ["launch_time.main=", "observed_model.main=", "client.main="] {
        assert!(!moved.contains(gone), "{gone} survived:\n{moved}");
    }
}

#[test]
fn a_seat_move_takes_the_release_of_the_harness_that_left_and_only_that_seats() {
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    let with = format!(
        "{}version.main=unknown timeout\nversion.spawned.0=0.171.0\n",
        seated()
    );
    let moved = super::reseated(&with, "main", &moving_to("lunam", "codex", NEW));
    assert!(!moved.contains("version.main"), "{moved}");
    assert!(moved.contains("version.spawned.0=0.171.0\n"), "{moved}");
    // The rows a seat holds before it ever measured anything stay untouched.
    let moved = super::reseated(&seated(), "main", &moving_to("lunam", "codex", NEW));
    assert!(!moved.contains("version."), "{moved}");
}

#[test]
fn a_seat_move_writes_the_new_tool_and_keeps_the_old_conversation_tagged() {
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    let moved = super::reseated(&seated(), "main", &moving_to("lunam", "codex", NEW));
    let value = |key: &str| crate::lifecycle::meta_value(moved.as_bytes(), key);
    assert_eq!(value("profile.main"), "lunam");
    assert_eq!(value("agent_bin.main"), "codex");
    assert_eq!(value("harness_session.main"), NEW);
    assert_eq!(value("launch_id.main"), "L-NEW");
    assert_eq!(value("capture_floor.main"), "5000");
    // The predecessor carries the tool that OWNS it, not the one arriving:
    // the successor's reader looks in a different store entirely.
    assert_eq!(
        value("harness_session_prior.main"),
        "claude:11111111-1111-4111-8111-111111111111"
    );
    // The seat beside it is untouched, every row.
    assert_eq!(value("profile.spawned.0"), "lunam");
    assert_eq!(value("agent_bin.spawned.0"), "codex");
    assert_eq!(
        value("harness_session.spawned.0"),
        "99999999-9999-4999-8999-999999999999"
    );
    assert_eq!(value("seat.main"), "lead");
    assert_eq!(value("session"), "work");
}

#[test]
fn a_seat_move_removes_every_row_that_belonged_to_the_tool_that_left() {
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    let moved = super::reseated(&seated(), "main", &moving_to("lunam", "codex", NEW));
    for gone in [
        "config_home.main",
        "config_home_base.main",
        "launch_time.main",
        "observed_model.main",
        "observed_model_pin.main",
        "client.main",
    ] {
        assert!(!moved.contains(&format!("{gone}=")), "{gone} survived");
    }
}

#[test]
fn a_seat_move_hands_on_no_conversation_it_cannot_prove() {
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    // `pending` is a claim about a capture that never completed, and the
    // predecessor list is addresses only.
    let pending = seated().replace(
        "harness_session.main=11111111-1111-4111-8111-111111111111",
        "harness_session.main=pending",
    );
    let moved = super::reseated(&pending, "main", &moving_to("lunam", "codex", NEW));
    assert!(!moved.contains("harness_session_prior.main="));
    assert_eq!(
        crate::lifecycle::meta_value(moved.as_bytes(), "harness_session.main"),
        NEW
    );
}

#[test]
fn the_seat_move_guard_refuses_a_slot_a_different_agent_now_holds() {
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    let text = seated();
    let move_to = moving_to("lunam", "codex", NEW);
    // The race this closes: a reseat holds the session's lifecycle lock,
    // so no second reseat interleaves — but a `retire` plus a re-`spawn`
    // can land a DIFFERENT seat on the slot, and that successor must not
    // inherit a move published for the one before it.
    assert_eq!(
        super::seat_move_for(&text, "main", "someone-else", &move_to),
        None
    );
    assert_eq!(
        super::seat_move_for(&text, "spawned.9", "lead", &move_to),
        None
    );
    // The seat the caller proved, and only that one, is written.
    let moved =
        super::seat_move_for(&text, "main", "lead", &move_to).expect("the seat the caller proved");
    assert_eq!(
        crate::lifecycle::meta_value(moved.as_bytes(), "profile.main"),
        "lunam"
    );
}

/// A retire plus a re-`spawn` of one name takes the same lowest free slot, so
/// only the launch id tells that successor from the seat a reseat proved dead.
mod reseat_heir {
    use super::super::{RewriteError, SeatMove, publish_seat_move_from};
    use super::{Scratch, moving_to, seated};
    use std::path::Path;

    type Answer = Result<(), RewriteError>;

    /// The reseat's own publication call, told which launch its caller proved.
    /// Six arguments cannot say it. Once only the second arm applies, delete
    /// this trait with both arms and call the function in `landed`.
    trait Publication<Arguments> {
        fn land(self, dir: &Path, proven: Option<&str>, to: &SeatMove<'_>) -> Answer;
    }

    impl<F> Publication<[(); 6]> for F
    where
        F: Fn(&Path, &str, &str, &SeatMove<'_>, bool, bool) -> Answer,
    {
        fn land(self, dir: &Path, _: Option<&str>, to: &SeatMove<'_>) -> Answer {
            self(dir, "spawned.0", "scout", to, false, false)
        }
    }

    impl<F> Publication<[(); 7]> for F
    where
        F: Fn(&Path, &str, &str, Option<&str>, &SeatMove<'_>, bool, bool) -> Answer,
    {
        fn land(self, dir: &Path, proven: Option<&str>, to: &SeatMove<'_>) -> Answer {
            self(dir, "spawned.0", "scout", proven, to, false, false)
        }
    }

    /// `scout` as its spawn and its first start record it.
    fn scout(launch: &str) -> String {
        let start = "launch_time.spawned.0=1300";
        format!("{}launch_id.spawned.0={launch}\n{start}\n", seated())
    }

    /// The meta once the move of the seat with the `proven` launch met
    /// `current`, and the call's answer: shown in a failure, never judged.
    fn landed(tag: &str, proven: Option<&str>, current: &str) -> std::io::Result<(String, Answer)> {
        let scratch = Scratch::new(tag);
        let path = scratch.0.join("meta");
        std::fs::write(&path, current)?;
        let to = moving_to("fable5", "claude", "22222222-2222-4222-8222-222222222222");
        let answer = publish_seat_move_from.land(&scratch.0, proven, &to);
        Ok((std::fs::read_to_string(&path)?, answer))
    }

    #[test]
    fn a_same_named_successor_never_inherits_a_pending_seat_move() {
        // Profile, conversation, launch and start are all the successor's own.
        let heir = scout("L-HEIR");
        for (tag, proven) in [("heir", Some("L-DEAD")), ("heir-legacy", None)] {
            let (after, answer) = landed(tag, proven, &heir).expect("scratch meta");
            assert_eq!(after, heir, "proven {proven:?}, answered {answer:?}");
        }
    }

    #[test]
    fn the_seat_the_reseat_proved_still_moves() {
        // A seat older than launch ids recorded none, at the proof and now.
        for (tag, proven, current) in [
            ("proven", Some("L-DEAD"), scout("L-DEAD")),
            ("proven-legacy", None, seated()),
        ] {
            let (after, answer) = landed(tag, proven, &current).expect("scratch meta");
            for row in [
                "seat.spawned.0=scout",
                "profile.spawned.0=fable5",
                "agent_bin.spawned.0=claude",
                "launch_id.spawned.0=L-NEW",
                "harness_session.spawned.0=22222222-2222-4222-8222-222222222222",
                "harness_session_prior.spawned.0=codex:99999999-9999-4999-8999-999999999999",
            ] {
                let there = after.lines().any(|line| line == row);
                assert!(there, "no {row}, answered {answer:?}:\n{after}");
            }
        }
    }

    #[test]
    fn a_damaged_launch_claim_never_passes_for_a_legacy_seat() {
        // A seat older than launch ids has no row at all. These claims are there
        // and name no single launch, so they must not pass for such a seat.
        for (tag, claim) in [
            ("claim-bare", "launch_id.spawned.0\n"),
            ("claim-empty", "launch_id.spawned.0=\n"),
            (
                "claim-repeated",
                "launch_id.spawned.0=L-DEAD\nlaunch_id.spawned.0=L-HEIR\n",
            ),
        ] {
            let damaged = seated() + claim;
            let (after, answer) = landed(tag, None, &damaged).expect("scratch meta");
            assert_eq!(after, damaged, "{tag}, answered {answer:?}");
        }
    }
}

#[test]
fn a_seat_move_that_writes_nothing_new_is_still_the_same_document() {
    // Idempotence is what makes the publication's "changed?" guard safe: a
    // second move to the SAME profile must not keep appending priors.
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    let once = super::reseated(&seated(), "main", &moving_to("lunam", "codex", NEW));
    let twice = super::reseated(&once, "main", &moving_to("lunam", "codex", NEW));
    assert_ne!(
        once, twice,
        "the second move retires the first conversation"
    );
    assert_eq!(
        crate::lifecycle::meta_value(twice.as_bytes(), "harness_session_prior.main"),
        format!("claude:11111111-1111-4111-8111-111111111111,codex:{NEW}")
    );
}

#[test]
fn observed_model_rows_read_as_one_validated_pair() {
    let meta = super::Meta::parse(
        "seat.main=lead\nprofile.main=fable5\nagent_bin.main=claude\nlaunch_id.main=L1\n\
         observed_model.main=Opus 5 (1M context)\nobserved_model_pin.main=fable\n",
    );
    assert_eq!(meta.observed_model("main"), Some("Opus 5 (1M context)"));
    assert_eq!(meta.observed_model_pin("main"), Some("fable"));
    assert_eq!(meta.observed_model("other"), None);
    assert_eq!(meta.observed_model_pin("main"), Some("fable"));

    // A row named twice says nothing: neither occurrence is a model.
    let duplicated = super::Meta::parse(
        "observed_model.main=fable\nobserved_model.main=opus\nobserved_model_pin.main=fable\n",
    );
    assert_eq!(duplicated.observed_model("main"), None);

    // Empty is absent; a control byte is never a model.
    assert_eq!(
        super::Meta::parse("observed_model.main=\n").observed_model("main"),
        None
    );
    assert_eq!(
        super::Meta::parse("observed_model.main=a\u{1}b\n").observed_model("main"),
        None
    );
    // A pin alone (no observed row) is a readable report-only pair half.
    let pin_only = super::Meta::parse("observed_model_pin.main=fable\n");
    assert_eq!(pin_only.observed_model_pin("main"), Some("fable"));
    assert_eq!(pin_only.observed_model("main"), None);
}

#[test]
fn the_observed_pair_is_published_and_cleared_as_one_guarded_identity() {
    use super::{ObservedEdit, ObservedPair, Rows};
    use crate::effort::Level;
    let dir = std::env::temp_dir().join(format!("ae-meta-observed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    std::fs::write(
        dir.join("meta"),
        "schema=2\nseat.main=lead\nprofile.main=fable5\nagent_bin.main=claude\nlaunch_id.main=L1\nobserved_effort.main=max\nobserved_effort.main\nlaunched.main\r\n",
    )
    .expect("meta");
    let pair = ObservedPair {
        model: "Opus 5".to_owned(),
        model_pin: Some("fable".to_owned()),
        effort: Some((Level::High, Level::Xhigh)),
    };
    let write = |agent: &str, tool, launch: &str, edit: ObservedEdit| {
        super::rewrite_observed(&dir, "main", agent, tool, launch, |_| edit)
    };
    let record = || ObservedEdit::Record {
        pair: pair.clone(),
        drop_launched: false,
    };
    let claude = crate::tool::ToolKind::Claude;
    write("lead", claude, "L1", record()).expect("publish");
    let text = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert_eq!(
        super::observed_pair(text.as_bytes(), "main"),
        Rows::Valid(pair.clone()),
        "a duplicated row is replaced by ONE: {text}"
    );

    // The same observation again is a no-op, byte for byte.
    write("lead", claude, "L1", record()).expect("no-op");
    assert_eq!(std::fs::read_to_string(dir.join("meta")).unwrap(), text);

    // A stale launch id, a renamed seat and another tool cannot write.
    for (agent, tool, launch) in [
        ("lead", claude, "L2"),
        ("other", claude, "L1"),
        ("lead", crate::tool::ToolKind::Codex, "L1"),
    ] {
        assert!(
            write(agent, tool, launch, record()).is_err(),
            "{agent}/{tool:?}/{launch}"
        );
    }

    // A baseline is three rows; a retire that drops it removes all seven.
    let baseline = super::Launched {
        start: "main:L1:42".to_owned(),
        model: None,
        effort: Some(Level::Xhigh),
    };
    write("lead", claude, "L1", ObservedEdit::Launch(baseline.clone())).expect("launch");
    let text = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert!(text.contains("launched_model.main=-\n"), "{text}");
    assert_eq!(
        super::launched(text.as_bytes(), "main"),
        Rows::Valid(baseline.clone())
    );
    // The same start again is byte for byte; a new one rewrites IN PLACE.
    write("lead", claude, "L1", ObservedEdit::Launch(baseline.clone())).expect("again");
    assert_eq!(std::fs::read_to_string(dir.join("meta")).unwrap(), text);
    let next = super::Launched {
        start: "main:L1:43".to_owned(),
        ..baseline
    };
    write("lead", claude, "L1", ObservedEdit::Launch(next.clone())).expect("next start");
    let moved = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert_eq!(moved, text.replace("main:L1:42", "main:L1:43"), "in place");
    // A bare CR claim beside a valid row is replaced too, by ONE.
    std::fs::write(dir.join("meta"), format!("{moved}launched_effort.main\r\n")).unwrap();
    write("lead", claude, "L1", ObservedEdit::Launch(next.clone())).expect("repair");
    let repaired = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert_eq!(
        super::launched(repaired.as_bytes(), "main"),
        Rows::Valid(next)
    );
    let retire = ObservedEdit::Retire {
        drop_launched: true,
    };
    write("lead", claude, "L1", retire).expect("clear");
    let text = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert!(!text.contains("observed_"), "{text}");
    // The dropped baseline takes the model and the effort, never the start.
    assert_eq!(
        super::launched(text.as_bytes(), "main"),
        Rows::Valid(super::Launched {
            start: "main:L1:43".to_owned(),
            model: None,
            effort: None,
        }),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_damaged_record_or_baseline_is_named_by_its_class() {
    use super::{Rows, launched, observed_pair};
    let pair = |rows: &str| observed_pair(rows.as_bytes(), "main");
    let base = |rows: &str| launched(rows.as_bytes(), "main");
    let model = "observed_model.main=Opus 5.5\nobserved_model_pin.main=fable\n";
    assert!(
        matches!(pair(model), Rows::Valid(_)),
        "the legacy two-row record"
    );
    for (rows, class) in [
        (format!("{model}observed_effort.main=high\n"), "partial"),
        (
            "observed_effort.main=high\nobserved_effort_pin.main=xhigh\n".to_owned(),
            "partial",
        ),
        (
            format!("{model}observed_effort.main=bogus\nobserved_effort_pin.main=xhigh\n"),
            "invalid",
        ),
        (
            format!("{model}observed_model.main=Fable 5.1\n"),
            "duplicate",
        ),
        ("observed_model.main=\n".to_owned(), "invalid"),
        (format!("{model}observed_model_pin.main\n"), "duplicate"),
    ] {
        assert_eq!(pair(&rows), Rows::Damaged(class), "{rows}");
    }
    // A bare claim is a row with no value, kept raw by the parse too.
    let claimed = format!("{model}observed_effort.main\nobserved_effort_pin.main=xhigh\n");
    assert_eq!(pair(&claimed), Rows::Damaged("invalid"));
    let parsed = super::Meta::parse(&claimed);
    assert_eq!(parsed.observed_record("main"), Rows::Damaged("invalid"));
    // A CR-ended value and a lossy U+FFFD are damage to BOTH readers.
    for rows in [
        model.replace("5.5\n", "5.5\r\n"),
        model.replace("5.5", "\u{fffd}"),
    ] {
        assert_eq!(pair(&rows), Rows::Damaged("invalid"), "{rows:?}");
        let parsed = super::Meta::parse(&rows);
        assert_eq!(parsed.observed_record("main"), Rows::Damaged("invalid"));
    }
    let good = "launched.main=main:L1:42\nlaunched_model.main=fable\nlaunched_effort.main=-\n";
    assert!(matches!(base(good), Rows::Valid(_)));
    assert_eq!(base(""), Rows::Absent);
    for (rows, class) in [
        ("launched.main=main:L1:42\n".to_owned(), "partial"),
        (good.replace("main:L1:42", "other:L1:42"), "invalid"),
        (good.replace("main:L1:42", "main:L1:pid"), "invalid"),
        (good.replace("effort.main=-", "effort.main=huge"), "invalid"),
        (format!("{good}launched.main=main:L2:7\n"), "duplicate"),
    ] {
        assert_eq!(base(&rows), Rows::Damaged(class), "{rows}");
    }
}

/// One fallback meta: the seat, its binary, its launch id, the
/// conversation `_run` composed from, and `extra` rows.
fn fallback_meta(dir: &std::path::Path, binary: &str, launch: &str, read: &str, extra: &str) {
    let bin = if binary.is_empty() {
        String::new()
    } else {
        format!("agent_bin.main={binary}\n")
    };
    std::fs::write(
        dir.join("meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=custom\n{bin}\
             launch_id.main={launch}\nharness_session.main={read}\n{extra}"
        ),
    )
    .expect("meta");
}

#[test]
fn a_fallback_on_a_capture_tool_republishes_a_fresh_capture_floor() {
    let dir = std::env::temp_dir().join(format!("ae-meta-capfloor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let gone = "0199c0de-1234-4890-abcd-ef0123456789";
    fallback_meta(&dir, "codex", "L1", gone, "capture_floor.main=1700000000\n");
    let before = crate::time::Timestamp::now().epoch();
    super::record_fallback_fresh(
        &dir,
        "main",
        "lead",
        crate::tool::ToolKind::Codex,
        "L1",
        gone,
        None,
    )
    .expect("record");
    let text = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert!(
        text.contains(&format!("harness_session_prior.main=codex:{gone}\n")),
        "{text}"
    );
    assert!(text.contains("harness_session.main=pending\n"), "{text}");
    let floor: i64 = text
        .lines()
        .find_map(|line| {
            line.strip_prefix("capture_floor.main=")
                .and_then(|value| value.parse().ok())
        })
        .expect("a capture floor row");
    assert!(
        floor >= before && floor > 1_700_000_000,
        "the floor is the fallback moment, not the planted one: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fallback_on_a_tool_that_needs_no_capture_leaves_the_floor_alone() {
    for (tag, binary, prior, tool, minted) in [
        (
            "claude",
            "claude",
            "claude:",
            crate::tool::ToolKind::Claude,
            None,
        ),
        (
            "mint",
            "claude",
            "claude:",
            crate::tool::ToolKind::Claude,
            Some("0199c0de-aaaa-4890-abcd-ef0123456789"),
        ),
        ("unknown", "", "", crate::tool::ToolKind::Unknown, None),
    ] {
        let dir =
            std::env::temp_dir().join(format!("ae-meta-capfloor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let gone = "0199c0de-1234-4890-abcd-ef0123456789";
        fallback_meta(&dir, binary, "L1", gone, "capture_floor.main=1000\n");
        super::record_fallback_fresh(&dir, "main", "lead", tool, "L1", gone, minted)
            .expect("record");
        let text = std::fs::read_to_string(dir.join("meta")).unwrap();
        assert!(
            text.contains(&format!("harness_session_prior.main={prior}{gone}\n")),
            "{tag}: {text}"
        );
        assert!(
            text.contains(&format!(
                "harness_session.main={}\n",
                minted.unwrap_or("pending")
            )),
            "{tag}: {text}"
        );
        assert!(
            text.contains("capture_floor.main=1000\n"),
            "{tag}: the planted floor is untouched: {text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_second_fallback_call_on_an_already_cleared_slot_writes_nothing() {
    // An unusable id records no predecessor, so both calls take the same
    // path and the second must be a byte-identical no-op — the floor
    // included.
    let dir = std::env::temp_dir().join(format!("ae-meta-capfloor-noop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    std::fs::write(
        dir.join("meta"),
        "schema=2\nseat.main=lead\nprofile.main=codex\nagent_bin.main=codex\n\
         launch_id.main=L1\nharness_session.main=u-9\ncapture_floor.main=1700000000\n",
    )
    .expect("meta");
    super::record_fallback_fresh(
        &dir,
        "main",
        "lead",
        crate::tool::ToolKind::Codex,
        "L1",
        "u-9",
        None,
    )
    .expect("record");
    let settled = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert!(
        settled.contains("harness_session.main=pending\n"),
        "{settled}"
    );
    assert!(
        !settled.contains("harness_session_prior"),
        "an unusable id records no predecessor: {settled}"
    );
    let floor: i64 = settled
        .lines()
        .find_map(|line| {
            line.strip_prefix("capture_floor.main=")
                .and_then(|value| value.parse().ok())
        })
        .expect("a capture floor row");
    assert!(floor > 1_700_000_000, "{settled}");
    // Age the floor by hand: a second call on the cleared slot must still
    // write nothing — the stale floor included — rather than refresh it.
    // (Without the re-age both calls could land in one clock second and a
    // rewrite would be invisible.)
    let aged = settled.replace(
        &format!("capture_floor.main={floor}\n"),
        "capture_floor.main=1700000000\n",
    );
    assert!(
        aged.contains("capture_floor.main=1700000000\n"),
        "{settled}"
    );
    std::fs::write(dir.join("meta"), &aged).expect("age the floor");
    super::record_fallback_fresh(
        &dir,
        "main",
        "lead",
        crate::tool::ToolKind::Codex,
        "L1",
        "pending",
        None,
    )
    .expect("no-op");
    let again = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert_eq!(again, aged, "the cleared slot writes nothing more");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fallback_guard_miss_writes_nothing() {
    // One pin per guard arm: another agent, another tool, a re-created
    // seat, a replaced conversation, an unusable mint, a missing launch
    // id — each refuses and leaves the meta byte-identical, so the caller
    // launches unnamed instead.
    let mint = Some("0199c0de-aaaa-4890-abcd-ef0123456789");
    let gone = "0199c0de-1234-4890-abcd-ef0123456789";
    for (tag, agent, tool, launch, read, minted, extra) in [
        (
            "agent",
            "hand",
            crate::tool::ToolKind::Claude,
            "L1",
            gone,
            mint,
            "",
        ),
        (
            "tool",
            "lead",
            crate::tool::ToolKind::Codex,
            "L1",
            gone,
            mint,
            "",
        ),
        (
            "launch",
            "lead",
            crate::tool::ToolKind::Claude,
            "L2",
            gone,
            mint,
            "",
        ),
        (
            "read",
            "lead",
            crate::tool::ToolKind::Claude,
            "L1",
            "0199c0de-ffff-4890-abcd-ef0123456789",
            mint,
            "",
        ),
        (
            "mint-bad",
            "lead",
            crate::tool::ToolKind::Claude,
            "L1",
            gone,
            Some("not-a-uuid"),
            "",
        ),
        (
            "mint-pending",
            "lead",
            crate::tool::ToolKind::Claude,
            "L1",
            gone,
            Some("pending"),
            "",
        ),
        (
            "mint-empty",
            "lead",
            crate::tool::ToolKind::Claude,
            "L1",
            gone,
            Some(""),
            "",
        ),
        (
            "no-launch",
            "lead",
            crate::tool::ToolKind::Claude,
            "",
            gone,
            mint,
            "",
        ),
        (
            "dup-launch",
            "lead",
            crate::tool::ToolKind::Claude,
            "L1",
            gone,
            mint,
            "launch_id.main=L1\n",
        ),
    ] {
        let dir = std::env::temp_dir().join(format!("ae-meta-guard-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        fallback_meta(&dir, "claude", "L1", gone, extra);
        let before = std::fs::read_to_string(dir.join("meta")).unwrap();
        let refused = super::record_fallback_fresh(&dir, "main", agent, tool, launch, read, minted);
        assert!(refused.is_err(), "{tag} refuses");
        let after = std::fs::read_to_string(dir.join("meta")).unwrap();
        assert_eq!(after, before, "{tag} writes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_fallback_without_any_launch_id_records() {
    // Absent == absent, commit_inner's rule: a seat that predates launch
    // ids still records its fallback.
    let dir = std::env::temp_dir().join(format!("ae-meta-nolaunch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let gone = "0199c0de-1234-4890-abcd-ef0123456789";
    let minted = "0199c0de-aaaa-4890-abcd-ef0123456789";
    std::fs::write(
        dir.join("meta"),
        format!(
            "schema=2\nseat.main=lead\nprofile.main=custom\nagent_bin.main=claude\n\
             harness_session.main={gone}\n"
        ),
    )
    .expect("meta");
    super::record_fallback_fresh(
        &dir,
        "main",
        "lead",
        crate::tool::ToolKind::Claude,
        "",
        gone,
        Some(minted),
    )
    .expect("record");
    let text = std::fs::read_to_string(dir.join("meta")).unwrap();
    assert!(
        text.contains(&format!("harness_session.main={minted}\n")),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_fallback_into_an_unwritable_session_refuses() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("ae-meta-ro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    fallback_meta(
        &dir,
        "claude",
        "L1",
        "0199c0de-1234-4890-abcd-ef0123456789",
        "",
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555))
        .expect("a read-only fixture dir");
    let refused = super::record_fallback_fresh(
        &dir,
        "main",
        "lead",
        crate::tool::ToolKind::Claude,
        "L1",
        "0199c0de-1234-4890-abcd-ef0123456789",
        Some("0199c0de-aaaa-4890-abcd-ef0123456789"),
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
        .expect("restored so the fixture can be removed");
    assert!(refused.is_err(), "an unwritable session refuses");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_rewrite_replaces_appends_or_drops_byte_for_byte_as_the_awk_does() {
    // Every expectation is written out, not derived from the same code
    // that produces it.
    use super::rewritten;
    let text = "mode=local\ngoal=old\nsession=s\n";
    assert_eq!(
        rewritten(text, "goal", Some("new")),
        "mode=local\ngoal=new\nsession=s\n",
        "replaced in place"
    );
    assert_eq!(
        rewritten("mode=local\n", "goal", Some("g")),
        "mode=local\ngoal=g\n",
        "appended when absent"
    );
    assert_eq!(
        rewritten("", "goal", Some("x")),
        "goal=x\n",
        "an empty meta gets the line"
    );
    assert_eq!(
        rewritten(text, "goal", None),
        "mode=local\nsession=s\n",
        "dropped"
    );
    assert_eq!(
        rewritten(text, "absent", None),
        text,
        "unset of an absent key is a no-op"
    );
    // A value containing `=` keeps nothing of the old value; a record
    // without `=` is its own key; an unterminated last record comes out
    // terminated, as awk's print terminates it.
    assert_eq!(
        rewritten("goal=a=b\nbare\nlast=1", "goal", Some("x")),
        "goal=x\nbare\nlast=1\n"
    );
    assert_eq!(rewritten("bare\n", "bare", None), "");
    // CRLF PARITY: a non-matching record keeps its CR verbatim; a matching
    // record's CR was part of its last field and goes with it.
    assert_eq!(
        rewritten("a=1\r\ngoal=old\r\nb=2\r\n", "goal", Some("new")),
        "a=1\r\ngoal=new\nb=2\r\n"
    );
    assert_eq!(
        rewritten("a=1\r\ngoal=old\r\nb=2\r\n", "goal", None),
        "a=1\r\nb=2\r\n"
    );
    assert_eq!(
        rewritten("bare\r\nlast=1", "goal", Some("x")),
        "bare\r\nlast=1\ngoal=x\n",
        "a bare CR record is not the key `bare`"
    );
    // DUPLICATE PARITY: every matching record is replaced, so a duplicated
    // key stays duplicated — a rewrite that healed a degraded meta would
    // hide the degradation the reader reports.
    assert_eq!(rewritten("k=1\nk=2\n", "k", Some("3")), "k=3\nk=3\n");
    assert_eq!(rewritten("k=1\nk=2\n", "k", None), "");
}

#[test]
fn the_legacy_server_backfill_publishes_one_typed_socket_pair() {
    let dir = std::env::temp_dir().join(format!("ae-meta-server-backfill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    std::fs::write(dir.join("meta"), "session=old\nmain_pane=%0\n").expect("legacy meta");

    super::backfill_server_socket(&dir, "/tmp/private/default").expect("backfill");

    assert_eq!(
        std::fs::read_to_string(dir.join("meta")).unwrap(),
        "session=old\nmain_pane=%0\ntmux_server_kind=socket\ntmux_server=/tmp/private/default\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_legacy_server_backfill_refuses_an_unusable_path_without_touching_meta() {
    let dir = std::env::temp_dir().join(format!(
        "ae-meta-server-backfill-invalid-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let original = "session=old\nmain_pane=%0\n";
    std::fs::write(dir.join("meta"), original).expect("legacy meta");

    assert!(super::backfill_server_socket(&dir, "relative/default").is_err());
    assert_eq!(std::fs::read_to_string(dir.join("meta")).unwrap(), original);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_legacy_server_backfill_never_replaces_a_pair_that_appeared_before_its_lock() {
    let dir = std::env::temp_dir().join(format!(
        "ae-meta-server-backfill-race-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let original = "session=old\ntmux_server_kind=name\ntmux_server=already-there\n";
    std::fs::write(dir.join("meta"), original).expect("paired meta");

    assert!(super::backfill_server_socket(&dir, "/tmp/private/default").is_err());
    assert_eq!(std::fs::read_to_string(dir.join("meta")).unwrap(), original);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_publishes_the_whole_document_once_and_refuses_over_an_existing_meta() {
    let dir = std::env::temp_dir().join(format!("ae-meta-init-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let content = "mode=local
schema=2
seat.main=lead
profile.main=fable5
agent_bin.main=claude
";
    super::init(&dir, content).expect("first init publishes");
    assert_eq!(
        std::fs::read_to_string(dir.join("meta")).unwrap(),
        content,
        "the file is exactly the document handed in"
    );
    // The roster it parses back is the complete v2 seat — never half-built.
    let meta = Meta::read(&dir).expect("readable");
    assert_eq!(meta.roster().len(), 1);
    assert_eq!(meta.roster()[0].name, "lead");
    assert_eq!(meta.roster()[0].profile.as_deref(), Some("fable5"));
    // A second init refuses: init is a create, never a clobber.
    let err = super::init(
        &dir,
        "mode=local
",
    )
    .unwrap_err();
    assert!(
        matches!(&err, super::RewriteError::NotWritten(why) if why.kind() == std::io::ErrorKind::AlreadyExists),
        "{err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("meta")).unwrap(),
        content,
        "the refused second init left the first byte-identical"
    );
    // No temp survives a successful publish.
    let temps: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("meta.tmp."))
        .collect();
    assert!(temps.is_empty(), "a staged temp was left behind: {temps:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

use super::{
    Anomaly, Meta, RecordedClient, RecordedConfigHome, RecordedConfigHomeBase, Selector,
    ServerSelector,
};
use std::path::PathBuf;

#[test]
fn sc_405l_the_well_formed_selector_forms_normalize_to_their_typed_facts() {
    // Transcribed from the row's mapping table, one case per line, opposed
    // so that a normalizer collapsing two of them fails rather than passes.
    for (text, expected, why) in [
        (
            "tmux_server_kind=name\ntmux_server=work\n",
            ServerSelector::Positive(Selector::Name("work".to_owned())),
            "kind=name + nonempty value",
        ),
        (
            "tmux_server_kind=socket\ntmux_server=/tmp/ae/s.sock\n",
            ServerSelector::Positive(Selector::Socket(PathBuf::from("/tmp/ae/s.sock"))),
            "kind=socket + nonempty ABSOLUTE value",
        ),
        (
            "tmux_server_kind=ambiguous\ntmux_server=work\n",
            ServerSelector::Ambiguous,
            "explicit ambiguous",
        ),
        (
            "tmux_server=work\n",
            ServerSelector::Positive(Selector::Name("work".to_owned())),
            "kind ABSENT + nonempty value is the legacy positive(name)",
        ),
        (
            "mode=local\n",
            ServerSelector::Missing,
            "both selector fields absent",
        ),
    ] {
        assert_eq!(Meta::parse(text).server_selector(), expected, "{why}");
    }
}

#[test]
fn sc_405l_all_four_readable_empty_combinations_are_missing() {
    // Kind absent/empty x value absent/empty.
    for (text, why) in [
        ("mode=local\n", "kind absent, value absent"),
        ("tmux_server=\n", "kind absent, value empty"),
        ("tmux_server_kind=\n", "kind empty, value absent"),
        (
            "tmux_server_kind=\ntmux_server=\n",
            "kind empty, value empty",
        ),
    ] {
        assert_eq!(
            Meta::parse(text).server_selector(),
            ServerSelector::Missing,
            "{why}"
        );
    }
}

#[test]
fn sc_405l_every_other_combination_is_ambiguous_and_confers_nothing() {
    for (text, why) in [
        (
            "tmux_server_kind=socket-ish\ntmux_server=work\n",
            "unknown kind",
        ),
        ("tmux_server_kind=name\ntmux_server=\n", "typed empty value"),
        ("tmux_server_kind=name\n", "typed value absent entirely"),
        (
            "tmux_server_kind=socket\ntmux_server=relative/s.sock\n",
            "non-absolute socket",
        ),
        (
            "tmux_server_kind=\ntmux_server=work\n",
            "present-but-EMPTY kind beside a nonempty value",
        ),
        (
            "tmux_server=work\ntmux_server=work\n",
            "duplicate EQUAL keys — agreeing is not the same as unambiguous",
        ),
        (
            "tmux_server=work\ntmux_server=other\n",
            "duplicate CONFLICTING keys",
        ),
        (
            "tmux_server_kind=name\ntmux_server_kind=socket\ntmux_server=/tmp/s\n",
            "duplicate conflicting KIND keys",
        ),
    ] {
        assert_eq!(
            Meta::parse(text).server_selector(),
            ServerSelector::Ambiguous,
            "{why}"
        );
    }
}

#[test]
fn sc_405l_an_absent_kind_and_an_empty_kind_are_different_answers() {
    // The gate requires these two fixtures to differ BY CONSTRUCTION: one
    // omits the key, the other writes it empty, and they normalize to
    // opposite sides of the entitlement line.
    let absent = Meta::parse("tmux_server=work\n");
    let empty = Meta::parse("tmux_server_kind=\ntmux_server=work\n");
    assert_eq!(
        absent.server_selector(),
        ServerSelector::Positive(Selector::Name("work".to_owned()))
    );
    assert_eq!(empty.server_selector(), ServerSelector::Ambiguous);
    assert_ne!(absent.server_selector(), empty.server_selector());
}

#[test]
fn sc_405l_a_name_payload_and_a_socket_payload_keep_their_types() {
    // Flattening both to a string would let one spelling address the
    // other's server.
    let by_name = Meta::parse("tmux_server_kind=name\ntmux_server=/tmp/x\n");
    let by_socket = Meta::parse("tmux_server_kind=socket\ntmux_server=/tmp/x\n");
    assert_eq!(
        by_name.server_selector(),
        ServerSelector::Positive(Selector::Name("/tmp/x".to_owned()))
    );
    assert_eq!(
        by_socket.server_selector(),
        ServerSelector::Positive(Selector::Socket(PathBuf::from("/tmp/x")))
    );
    assert_ne!(by_name.server_selector(), by_socket.server_selector());
}

#[test]
fn sc_405l_reading_the_selector_never_loses_the_rest_of_the_meta() {
    // The family left catch-all; nothing else did.
    let meta = Meta::parse(
        "mode=local\ntmux_server_kind=name\ntmux_server=work\nae_path=/usr/local/bin/ae\n",
    );
    assert_eq!(meta.mode(), Some("local"));
    assert_eq!(
        meta.server_selector(),
        ServerSelector::Positive(Selector::Name("work".to_owned()))
    );
    assert_eq!(
        meta.anomalies(),
        [Anomaly::UnknownKey {
            key: "ae_path".to_owned(),
            line: 4
        }],
        "the selector keys are consumed; every other unknown key is still merely tolerated"
    );
}

#[test]
fn sc_405a_a_value_may_contain_the_separator_because_the_split_is_on_the_first_equals() {
    let meta = Meta::parse("goal=ship a=b=c\n");
    assert_eq!(meta.goal(), Some("ship a=b=c"));
    assert!(meta.anomalies().is_empty());
}

#[test]
fn sc_405a_a_line_with_no_equals_is_an_anomaly_not_a_key() {
    let meta = Meta::parse("mode=local\nthis is not a key value line\n");
    assert_eq!(meta.mode(), Some("local"));
    assert_eq!(meta.anomalies(), [Anomaly::MalformedLine { line: 2 }]);
}

#[test]
fn sc_405a_an_empty_value_is_a_value() {
    let meta = Meta::parse("goal=\n");
    assert_eq!(meta.goal(), Some(""));
    assert!(meta.anomalies().is_empty());
}

#[test]
fn sc_405b_the_four_context_keys_are_read() {
    let meta = Meta::parse(concat!(
        "mode=worktree\n",
        "origin=/home/c/projects/ae\n",
        "work_dir=/home/c/.ae/worktrees/x\n",
        "goal=ship the login flow\n",
    ));
    assert_eq!(meta.mode(), Some("worktree"));
    assert_eq!(meta.origin(), Some("/home/c/projects/ae"));
    assert_eq!(meta.work_dir(), Some("/home/c/.ae/worktrees/x"));
    assert_eq!(meta.goal(), Some("ship the login flow"));
    assert!(meta.anomalies().is_empty());
}

#[test]
fn frozen_human_subline_version_is_retained_without_becoming_an_unknown_key() {
    let meta = Meta::parse("mode=local\nae_version=0.2.1\n");
    assert_eq!(meta.ae_version(), Some("0.2.1"));
    assert!(meta.anomalies().is_empty());
}

#[test]
fn sc_405c_the_binary_may_be_recorded_before_the_identity() {
    let meta = Meta::parse("agent_bin.main=claude\nseat.main=lead\n");
    let roster = meta.roster();
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0].binary.as_deref(), Some("claude"));
    assert_eq!(roster[0].name, "lead");
}

#[test]
fn a_binary_with_no_identity_is_not_an_agent() {
    let meta = Meta::parse("agent_bin.worker.3=codex\n");
    assert!(meta.roster().is_empty());
    assert!(
        meta.anomalies().is_empty(),
        "not an anomaly, just not an agent"
    );
}

#[test]
fn sc_405d_an_unknown_key_is_recorded_rather_than_interpreted_or_ignored() {
    // UNCLASSIFIED: the parser refuses to decide, and says so.
    let meta = Meta::parse("mode=local\nae_path=/usr/local/bin/ae\nwatchdog=1234\n");
    assert_eq!(meta.mode(), Some("local"));
    assert_eq!(
        meta.anomalies(),
        [
            Anomaly::UnknownKey {
                key: "ae_path".to_owned(),
                line: 2
            },
            Anomaly::UnknownKey {
                key: "watchdog".to_owned(),
                line: 3
            }
        ]
    );
}

/// Identity v2 (P1).
#[test]
fn identity_v2_a_seat_carries_name_profile_and_harness_session() {
    let meta = Meta::parse(concat!(
        "schema=2\n",
        "seat.main=lead\n",
        "profile.main=fable5\n",
        "harness_session.main=e795c9e9\n",
        "agent_bin.main=claude\n",
    ));
    assert_eq!(meta.schema(), Some("2"));
    let roster = meta.roster();
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0].slot, "main");
    assert_eq!(roster[0].name, "lead");
    assert_eq!(roster[0].profile.as_deref(), Some("fable5"));
    assert_eq!(roster[0].harness_session.as_deref(), Some("e795c9e9"));
    assert_eq!(roster[0].binary.as_deref(), Some("claude"));
    assert_eq!(roster[0].reference(), "lead", "the display ref is the name");
    assert!(
        meta.anomalies().is_empty(),
        "every v2 key is read, none is unknown"
    );
}

#[test]
fn config_home_rows_are_typed_and_hostile_shapes_are_invalid() {
    for (value, expected) in [
        (
            "/accounts/claude",
            RecordedConfigHome::Path(PathBuf::from("/accounts/claude")),
        ),
        ("absent", RecordedConfigHome::Absent),
        ("unknown", RecordedConfigHome::Unknown),
    ] {
        for text in [
            format!("seat.main=lead\nconfig_home.main={value}\n"),
            format!("config_home.main={value}\nseat.main=lead\n"),
        ] {
            let meta = Meta::parse(&text);
            assert_eq!(meta.roster()[0].config_home, expected, "{text:?}");
            assert!(meta.anomalies().is_empty(), "{text:?}");
        }
    }
    for text in [
        "seat.main=lead\nconfig_home.main=implicit:/accounts/claude\nconfig_home_base.main=/people/lead\n",
        "config_home_base.main=/people/lead\nconfig_home.main=implicit:/accounts/claude\nseat.main=lead\n",
    ] {
        let meta = Meta::parse(text);
        assert_eq!(
            meta.roster()[0].config_home,
            RecordedConfigHome::Implicit(PathBuf::from("/accounts/claude")),
            "{text:?}"
        );
        assert_eq!(
            meta.roster()[0].config_home_base,
            RecordedConfigHomeBase::Path(PathBuf::from("/people/lead")),
            "{text:?}"
        );
        assert!(meta.anomalies().is_empty(), "{text:?}");
    }

    for text in [
        "seat.main=lead\nconfig_home.main=relative\n",
        "config_home.main=\nseat.main=lead\n",
        "seat.main=lead\nconfig_home.main\n",
        "config_home.main\nseat.main=lead\n",
        "seat.main=lead\nconfig_home.main=/one\nconfig_home.main=/two\n",
        "config_home.main=/one\nconfig_home.main=/two\nseat.main=lead\n",
        "seat.main=lead\nconfig_home.main=implicit:/one\nconfig_home_base.main=relative\n",
        "config_home_base.main\nconfig_home.main=implicit:/one\nseat.main=lead\n",
        "config_home_base.main=/one\nconfig_home_base.main=/two\nconfig_home.main=implicit:/store\nseat.main=lead\n",
    ] {
        let meta = Meta::parse(text);
        assert_eq!(
            meta.roster()[0].config_home,
            RecordedConfigHome::Invalid,
            "{text:?}"
        );
        assert!(
            meta.anomalies().iter().any(|anomaly| matches!(
                anomaly,
                Anomaly::MalformedRosterEntry { .. } | Anomaly::DuplicateKey { .. }
            )),
            "{text:?}"
        );
    }
    assert_eq!(
        Meta::parse("seat.main=lead\n").roster()[0].config_home,
        RecordedConfigHome::Missing,
        "the optional row keeps old v2 metadata readable"
    );
    assert_eq!(
        Meta::parse("seat.main=lead\nconfig_home.main=implicit:/store\n").roster()[0].config_home,
        RecordedConfigHome::Invalid,
        "an implicit store without its HOME base is unusable"
    );
}

#[test]
fn client_rows_are_typed_and_hostile_shapes_are_invalid_never_missing() {
    // Label: exactly one well-formed row, both orders, no anomaly.
    for text in [
        "seat.main=lead\nclient.main=cc-work\n",
        "client.main=cc-work\nseat.main=lead\n",
    ] {
        let meta = Meta::parse(text);
        assert_eq!(
            meta.roster()[0].client,
            RecordedClient::Label("cc-work".to_owned()),
            "{text:?}"
        );
        assert!(meta.anomalies().is_empty(), "{text:?}");
    }
    // Missing: the row is absent — no override was recorded.
    assert_eq!(
        Meta::parse("seat.main=lead\n").roster()[0].client,
        RecordedClient::Missing,
        "absence of evidence, never a derived label"
    );
    // Invalid: empty, duplicated or malformed — every one fails closed,
    // exactly like `config_home` and never like `profile`'s collapse.
    let long = "a".repeat(65);
    let hostile: Vec<String> = [
        "seat.main=lead\nclient.main=\n",
        "client.main=\nseat.main=lead\n",
        "seat.main=lead\nclient.main\n",
        "client.main\nseat.main=lead\n",
        "seat.main=lead\nclient.main=cc-work\nclient.main=cc\n",
        "client.main=cc-work\nclient.main=cc\nseat.main=lead\n",
        "seat.main=lead\nclient.main=cc alt\n",
        "seat.main=lead\nclient.main=fablex@cc-work\n",
        "seat.main=lead\nclient.main=-lead\n",
        "seat.main=lead\nclient.main=_lead\n",
        "seat.main=lead\nclient.main=cc\talt\n",
    ]
    .iter()
    .map(ToString::to_string)
    .chain([format!("seat.main=lead\nclient.main={long}\n")])
    .collect();
    for text in &hostile {
        let meta = Meta::parse(text);
        assert_eq!(meta.roster()[0].client, RecordedClient::Invalid, "{text:?}");
        assert!(
            meta.anomalies().iter().any(|anomaly| matches!(
                anomaly,
                Anomaly::MalformedRosterEntry { .. }
                    | Anomaly::DuplicateKey { .. }
                    | Anomaly::MalformedLine { .. }
            )),
            "{text:?}"
        );
    }
    // Only a label round-trips; Missing and Invalid emit no row.
    assert_eq!(
        RecordedClient::Label("cc-work".to_owned()).record_value(),
        Some("cc-work".to_owned())
    );
    assert_eq!(RecordedClient::Missing.record_value(), None);
    assert_eq!(RecordedClient::Invalid.record_value(), None);
}

#[test]
fn identity_v2_metadata_rows_may_precede_their_seat() {
    // Same rule as `agent_bin`: profile/harness wait for the seat, never
    // create a half-built entry, and a slot that never gets one is not an
    // agent.
    let meta = Meta::parse(concat!(
        "profile.worker.0=gpt56sol\n",
        "harness_session.worker.0=abc\n",
        "agent_bin.worker.0=codex\n",
        "seat.worker.0=colead\n",
        "profile.worker.9=orphan\n",
    ));
    let roster = meta.roster();
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0].slot, "worker.0");
    assert_eq!(roster[0].name, "colead");
    assert_eq!(roster[0].profile.as_deref(), Some("gpt56sol"));
    assert_eq!(roster[0].harness_session.as_deref(), Some("abc"));
    assert_eq!(roster[0].binary.as_deref(), Some("codex"));
    assert!(
        meta.anomalies().is_empty(),
        "an orphan profile row is not an agent and not an anomaly"
    );
}

#[test]
fn identity_v2_a_seat_without_a_profile_is_still_an_agent() {
    let meta = Meta::parse("seat.spawned.3=builder\n");
    let roster = meta.roster();
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0].name, "builder");
    assert_eq!(
        roster[0].profile, None,
        "metadata is optional; identity is not"
    );
    assert_eq!(roster[0].reference(), "builder");
}

#[test]
fn identity_v2_an_empty_seat_name_is_a_malformed_roster_entry() {
    let meta = Meta::parse("seat.main=\nprofile.main=fable5\n");
    assert!(meta.roster().is_empty());
    assert_eq!(
        meta.anomalies(),
        [Anomaly::MalformedRosterEntry {
            key: "seat.main".to_owned(),
            line: 1
        }]
    );
}

#[test]
fn identity_v2_duplicate_metadata_keys_invalidate_only_that_field() {
    let meta = Meta::parse(concat!(
        "seat.main=lead\n",
        "profile.main=fable5\n",
        "profile.main=opus5\n",
        "harness_session.main=one\n",
    ));
    let roster = meta.roster();
    assert_eq!(roster.len(), 1, "the seat survives a duplicate profile row");
    assert_eq!(
        roster[0].profile, None,
        "neither profile value is published"
    );
    assert_eq!(roster[0].harness_session.as_deref(), Some("one"));
    // A duplicate SEAT is an identity in doubt: no agent, like a duplicate agent.<slot>.
    let meta = Meta::parse("seat.main=lead\nseat.main=lead\n");
    assert!(meta.roster().is_empty());
}

/// Colead P1 gate BLOCKER-1: v2 metadata rows must never rewrite a v1
/// identity, in EITHER order.
/// Colead P1 gate BLOCKER-2: mixed-schema detection is by raw KEY claim,
/// so a malformed, bare or duplicated FIRST claim (which leaves no entry)
/// cannot let the other schema resurrect the slot — in both orders.
/// Colead P1 gate IMPORTANT-1: under v2 the NAME is the identity, so one
/// name on two seats is one identity in doubt — every v2 seat carrying it
/// is dropped, in both orders; a v1 row keeps its `alias:name` ref.
#[test]
fn identity_v2_a_name_on_two_seats_is_dropped_from_both_in_both_orders() {
    for text in [
        "seat.main=lead\nseat.worker.0=lead\n",
        "seat.worker.0=lead\nseat.main=lead\n",
    ] {
        let meta = Meta::parse(text);
        assert!(meta.roster().is_empty(), "{text:?}");
        assert_eq!(
            meta.anomalies(),
            [Anomaly::DuplicateName {
                name: "lead".to_owned(),
                line: 2
            }],
            "{text:?}"
        );
    }
    // A third seat with the doubtful name is dropped too; distinct names
    // beside it survive.
    let meta = Meta::parse(
        "seat.main=lead\nseat.worker.0=lead\nseat.spawned.0=lead\nseat.spawned.1=builder\n",
    );
    assert_eq!(meta.roster().len(), 1);
    assert_eq!(meta.roster()[0].name, "builder");
    assert_eq!(
        meta.anomalies()
            .iter()
            .filter(|a| matches!(a, Anomaly::DuplicateName { .. }))
            .count(),
        2
    );
    // CONTROLS — the check is not over-strong: distinct names and a
    // single seat.
    let meta = Meta::parse("seat.main=lead\nseat.worker.0=colead\n");
    assert_eq!(meta.roster().len(), 2);
    assert!(meta.anomalies().is_empty());
    let meta = Meta::parse("seat.main=lead\n");
    assert_eq!(meta.roster().len(), 1);
    assert!(meta.anomalies().is_empty());
}

/// Colead P1 round-2 IMPORTANT-1: metadata that ATTACHED to a v2 seat is
/// reclassified as unknown when the slot turns out mixed — the answer the
/// other order already gave.
/// Colead P1 round-2 IMPORTANT-2: an EMPTY metadata row is judged by the
/// slot's schema first — unknown on v1 (both orders), absent metadata on v2.
#[test]
fn identity_v2_an_empty_metadata_row_is_absent_metadata_in_both_orders() {
    for text in [
        "seat.main=lead\nprofile.main=\n",
        "profile.main=\nseat.main=lead\n",
        "seat.main=lead\nharness_session.main=\n",
        "harness_session.main=\nseat.main=lead\n",
    ] {
        let meta = Meta::parse(text);
        assert_eq!(meta.roster().len(), 1, "{text:?}");
        assert_eq!(meta.roster()[0].profile, None, "{text:?}");
        assert_eq!(meta.roster()[0].harness_session, None, "{text:?}");
        assert!(
            meta.anomalies().is_empty(),
            "{text:?} → {:?}",
            meta.anomalies()
        );
    }
}

/// Colead P1 round-4 IMPORTANT-1: v2 metadata classification is decided
/// from RAW v1 claims, so a metadata row's anomaly KIND is the same in both
/// orders — even when the v1 claim is MALFORMED or BARE, and even across a
/// duplicate-metadata-then-mixed sequence.
/// Colead P1 round-2 IMPORTANT-3: a bare `seat.<slot>` beside a keyed one
/// is a repeated v2 claim — the slot stays absent in both orders, as the
/// archive reader (which counts lines) already refuses it.
#[test]
fn identity_v2_a_bare_seat_row_beside_a_keyed_one_is_a_repeated_claim() {
    for text in ["seat.main\nseat.main=lead\n", "seat.main=lead\nseat.main\n"] {
        let meta = Meta::parse(text);
        assert!(meta.roster().is_empty(), "{text:?}");
        assert!(
            meta.anomalies()
                .iter()
                .any(|a| matches!(a, Anomaly::DuplicateKey { key, .. } if key == "seat.main")),
            "{text:?} → {:?}",
            meta.anomalies()
        );
        assert!(
            meta.anomalies()
                .iter()
                .any(|a| matches!(a, Anomaly::MalformedLine { .. })),
            "{text:?}"
        );
    }
    // Two bare rows: absent as well, one DuplicateKey.
    let meta = Meta::parse("seat.main\nseat.main\n");
    assert!(meta.roster().is_empty());
    assert_eq!(
        meta.anomalies()
            .iter()
            .filter(|a| matches!(a, Anomaly::DuplicateKey { .. }))
            .count(),
        1
    );
    // A keyed repeat is recorded ONCE (by the duplicate-key check).
    let meta = Meta::parse("seat.main=lead\nseat.main=other\n");
    assert!(meta.roster().is_empty());
    assert_eq!(
        meta.anomalies(),
        [Anomaly::DuplicateKey {
            key: "seat.main".to_owned(),
            line: 2
        }]
    );
}

#[test]
fn sc_405e_a_duplicate_key_invalidates_the_field_rather_than_picking_one() {
    // Precedence is UNCLASSIFIED.
    let meta = Meta::parse("goal=first\ngoal=second\n");
    assert_eq!(meta.goal(), None, "neither occurrence is published");
    assert_eq!(
        meta.anomalies(),
        [Anomaly::DuplicateKey {
            key: "goal".to_owned(),
            line: 2
        }]
    );
}

#[test]
fn sc_405e_invalidation_is_per_field_and_leaves_the_rest_intact() {
    let meta = Meta::parse("mode=local\ngoal=first\ngoal=second\norigin=/src\n");
    assert_eq!(meta.goal(), None);
    assert_eq!(meta.mode(), Some("local"), "an untouched key is untouched");
    assert_eq!(meta.origin(), Some("/src"));
}

#[test]
fn the_idle_nudge_pin_reads_once_and_invalidates_like_every_other_key() {
    let resolve = |text: &str| {
        let meta = Meta::parse(text);
        let (recorded, doubled) = meta.idle_nudge_pin();
        super::resolve_idle_nudge_secs(recorded, doubled, 300)
    };
    assert_eq!(resolve("idle_nudge_secs=420\n"), Some(420));
    assert_eq!(
        resolve("idle_nudge_secs=soon\n"),
        None,
        "an unusable value FAILS CLOSED; it does not fall back to 300"
    );
    assert_eq!(
        resolve("idle_nudge_secs=\n"),
        None,
        "an empty value is a row that cannot be used, not an absent row"
    );
    assert_eq!(
        resolve("idle_nudge_secs=60\nidle_nudge_secs=120\n"),
        None,
        "a doubled key is unusable, not picked"
    );
    assert_eq!(
        resolve("mode=local\n"),
        Some(300),
        "an ABSENT row takes the caller's fallback"
    );
}

#[test]
fn done_confirmations_accepts_one_digit_and_falls_back_with_one_note() {
    for value in 0..=9 {
        assert_eq!(
            super::resolve_done_confirmations(Some(&value.to_string()), false, 2),
            (value, None)
        );
    }
    for raw in ["10", "-1", "x", ""] {
        let (value, note) = super::resolve_done_confirmations(Some(raw), false, 2);
        assert_eq!(value, 2, "{raw:?} falls back");
        assert!(
            note.as_deref()
                .is_some_and(|note| note.contains("done_confirmations") && note.len() <= 80),
            "{raw:?} leaves one bounded visible note"
        );
    }
    assert!(
        super::resolve_done_confirmations(Some("2"), true, 2)
            .1
            .is_some()
    );
}

#[test]
fn done_confirmations_meta_row_is_absorbed_and_invalidated() {
    let resolve = |text: &str| {
        let meta = Meta::parse(text);
        let pin = meta.done_confirmations_pin();
        (
            (pin.0.map(str::to_owned), pin.1),
            super::resolve_done_confirmations(pin.0, pin.1, 2),
        )
    };
    assert_eq!(
        resolve("done_confirmations=5\n"),
        ((Some("5".to_owned()), false), (5, None)),
        "the read side consumes the recorded row rather than its default"
    );

    let (pin, resolved) = resolve("done_confirmations=5\ndone_confirmations=6\n");
    assert_eq!(pin, (None, true), "a duplicate invalidates the raw row");
    assert_eq!(resolved.0, 2, "a duplicate falls back to the default");
}

#[test]
fn a_duplicate_launch_id_invalidates_only_its_slot() {
    let meta = Meta::parse("launch_id.main=L1\nlaunch_id.worker.1=L2\nlaunch_id.main=L3\n");
    assert_eq!(meta.launch_id("main"), None);
    assert_eq!(
        meta.launch_id("worker.1"),
        Some("L2"),
        "invalidating one launch witness must retain every other slot"
    );
}

#[test]
fn sc_405e_every_retained_scalar_key_invalidates_the_same_way() {
    // One field tested is one field proven.
    type Accessor = fn(&Meta) -> Option<&str>;
    let read: [(&str, Accessor); 5] = [
        ("mode", Meta::mode),
        ("origin", Meta::origin),
        ("work_dir", Meta::work_dir),
        ("goal", Meta::goal),
        ("ae_version", Meta::ae_version),
    ];
    for (key, accessor) in read {
        let once = Meta::parse(&format!("{key}=only\n"));
        assert_eq!(accessor(&once), Some("only"), "{key} reads when named once");

        let twice = Meta::parse(&format!("{key}=first\n{key}=second\n"));
        assert_eq!(accessor(&twice), None, "{key} is invalidated when doubled");
        assert_eq!(
            twice.anomalies(),
            [Anomaly::DuplicateKey {
                key: key.to_owned(),
                line: 2
            }],
            "{key}"
        );
    }
}

#[test]
fn sc_405e_a_doubly_named_slot_contributes_no_agent() {
    // Membership is roster-defined, so a slot whose identity is in
    // doubt supplies no agent rather than a guessed one.
    let meta = Meta::parse(concat!(
        "seat.main=lead\n",
        "seat.main=someone-else\n",
        "seat.worker.0=coworker\n",
    ));
    assert_eq!(
        meta.roster()
            .iter()
            .map(|e| e.slot.as_str())
            .collect::<Vec<_>>(),
        ["worker.0"],
        "the doubled slot is gone, the sound one stays"
    );
    assert_eq!(meta.anomalies().len(), 1);
}

#[test]
fn sc_405e_a_doubled_binary_leaves_the_agent_without_one() {
    let meta = Meta::parse(concat!(
        "seat.main=lead\n",
        "agent_bin.main=claude\n",
        "agent_bin.main=codex\n",
    ));
    let roster = meta.roster();
    assert_eq!(roster.len(), 1, "the identity is not in doubt");
    assert_eq!(roster[0].binary, None, "but which binary is");
}

#[test]
fn sc_405e_a_doubled_binary_seen_before_its_identity_is_dropped_too() {
    let meta = Meta::parse(concat!(
        "agent_bin.main=claude\n",
        "agent_bin.main=codex\n",
        "seat.main=lead\n",
    ));
    let roster = meta.roster();
    assert_eq!(roster.len(), 1);
    assert_eq!(
        roster[0].binary, None,
        "the pending value is invalidated too"
    );
}

#[test]
fn blank_lines_and_a_missing_final_newline_are_both_ordinary() {
    let meta = Meta::parse("mode=local\n\n\ngoal=x");
    assert_eq!(meta.mode(), Some("local"));
    assert_eq!(meta.goal(), Some("x"));
    assert!(meta.anomalies().is_empty());
}

#[test]
fn a_carriage_return_is_line_ending_not_value() {
    let meta = Meta::parse("work_dir=/tmp/x\r\nmode=local\r\n");
    assert_eq!(meta.work_dir(), Some("/tmp/x"));
    assert_eq!(meta.mode(), Some("local"));
}

#[test]
fn an_empty_meta_yields_nothing_and_complains_about_nothing() {
    let meta = Meta::parse("");
    assert_eq!(meta.mode(), None);
    assert!(meta.roster().is_empty());
    assert!(meta.anomalies().is_empty());
}

#[test]
fn anomalies_present_their_line_so_a_report_can_point_at_it() {
    assert_eq!(
        Anomaly::UnknownKey {
            key: "tmux_server".to_owned(),
            line: 7
        }
        .to_string(),
        "unknown meta key tmux_server at line 7"
    );
    assert_eq!(
        Anomaly::MalformedLine { line: 3 }.to_string(),
        "malformed meta line 3"
    );
    assert_eq!(
        Anomaly::DuplicateKey {
            key: "goal".to_owned(),
            line: 9
        }
        .to_string(),
        "duplicate meta key goal at line 9"
    );
    assert_eq!(
        Anomaly::MalformedRosterEntry {
            key: "seat.main".to_owned(),
            line: 2
        }
        .to_string(),
        "malformed roster entry seat.main at line 2"
    );
    assert_eq!(
        Anomaly::LegacyRoster {
            slot: "main".to_owned(),
            line: 4
        }
        .to_string(),
        "slot main carries the retired v1 roster agent.main (line 4): \
         this session is not served by this ae"
    );
}

#[test]
fn a_retired_v1_roster_row_names_no_seat_and_says_so_out_loud() {
    // This ae does not read `agent.<slot>` into a seat, and a v1 session is
    // one to start over from. The row is REPORTED rather than dropped — a
    // silent drop would render a v1 session
    // identically to a healthy one whose roster is simply empty.
    let meta = Meta::parse(concat!(
        "mode=local\n",
        "agent.main=claude:lead:e795c9e9\n",
        "agent_bin.main=claude\n",
        "agent.worker.0=codex:coworker\n",
    ));
    assert!(meta.roster().is_empty(), "no seat comes from a v1 row");
    assert_eq!(meta.mode(), Some("local"), "the rest still reads");
    let legacy: Vec<&str> = meta
        .anomalies()
        .iter()
        .filter_map(|anomaly| match anomaly {
            Anomaly::LegacyRoster { slot, .. } => Some(slot.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(legacy, ["main", "worker.0"], "every row is named");
    assert!(
        meta.anomalies()[0]
            .to_string()
            .contains("not served by this ae"),
        "the anomaly says why: {:?}",
        meta.anomalies()[0]
    );
}

#[test]
fn a_sole_value_is_the_one_a_key_names_exactly_once() {
    use super::{first_value, sole_value};
    // The contrast with `first_value` IS the point, so both are asserted on
    // the same inputs: `first_value` answers "what does the first record
    // say", which is right where a later duplicate is harmless; this
    // answers "does the file say ONE thing", which is what a flag guarding
    // behavior needs.
    let once = b"session=x\nmeta_agent=true\n";
    assert_eq!(sole_value(once, "meta_agent"), Some(b"true".as_slice()));
    assert_eq!(first_value(once, "meta_agent"), Some(b"true".as_slice()));

    for doubled in [
        &b"meta_agent=true\nmeta_agent=false\n"[..],
        &b"meta_agent=true\nmeta_agent=true\n"[..],
        &b"meta_agent=false\nsession=x\nmeta_agent=true\n"[..],
    ] {
        assert_eq!(
            sole_value(doubled, "meta_agent"),
            None,
            "a key named twice does not say one thing"
        );
        assert!(
            first_value(doubled, "meta_agent").is_some(),
            "the control: `first_value` still answers, which is exactly why \
             a flag must not be read with it"
        );
    }

    assert_eq!(sole_value(b"session=x\n", "meta_agent"), None, "absent");
    // An empty value is a value: present once, and it is the empty string.
    assert_eq!(sole_value(b"meta_agent=\n", "meta_agent"), Some(&b""[..]));
    // The key match is a whole prefix up to `=`, not a substring.
    assert_eq!(sole_value(b"not_meta_agent=true\n", "meta_agent"), None);
    assert_eq!(sole_value(b"meta_agent_x=true\n", "meta_agent"), None);
}

#[test]
fn meta_agent_role_is_byte_exact_and_three_valued() {
    use super::{MetaAgentRole, meta_agent_role};

    assert_eq!(meta_agent_role(b"meta_agent=true\n"), MetaAgentRole::Role);
    assert_eq!(
        meta_agent_role(b"session=ordinary\n"),
        MetaAgentRole::Absent
    );
    for damaged in [
        &b"meta_agent=true\r\n"[..],
        &b"meta_agent\n"[..],
        &b"meta_agent=\n"[..],
        &b"meta_agent=truth\n"[..],
        &b"meta_agent=true\nmeta_agent=false\n"[..],
        &b"meta_agent=false\nmeta_agent=true\n"[..],
    ] {
        assert_eq!(
            meta_agent_role(damaged),
            MetaAgentRole::Damaged,
            "{damaged:?}"
        );
    }
}

#[test]
fn seat_work_dir_row_parses_to_recorded_path() {
    use super::{Meta, RecordedWorkDir};
    let meta = Meta::parse("seat.main=lead\nwork_dir.main=/w/target\n");
    assert!(meta.anomalies().is_empty());
    assert_eq!(
        meta.roster()[0].work_dir,
        RecordedWorkDir::Path(std::path::PathBuf::from("/w/target"))
    );
    // A row read BEFORE its seat still attaches; spaces are content.
    let meta = Meta::parse("work_dir.spawned.0=/w/with space\nseat.spawned.0=scout\n");
    assert!(meta.anomalies().is_empty());
    assert_eq!(
        meta.roster()[0].work_dir,
        RecordedWorkDir::Path(std::path::PathBuf::from("/w/with space"))
    );
    // No row is Missing, and the scalar row is untouched by the prefix.
    let meta = Meta::parse("work_dir=/session\nseat.main=lead\n");
    assert_eq!(meta.roster()[0].work_dir, RecordedWorkDir::Missing);
    assert_eq!(meta.work_dir(), Some("/session"));
}

#[test]
fn seat_work_dir_malformed_values_are_invalid_and_reported() {
    use super::{Anomaly, Meta, RecordedWorkDir};
    for (bad, detail) in [
        ("", "empty value"),
        ("relative/path", "not an absolute path"),
        ("/x/\u{7}/y", "control characters"),
    ] {
        let meta = Meta::parse(&format!("seat.main=lead\nwork_dir.main={bad}\n"));
        assert_eq!(
            meta.roster()[0].work_dir,
            RecordedWorkDir::Invalid(detail),
            "{bad:?}"
        );
        assert!(
            meta.anomalies().iter().any(|a| matches!(
                a,
                Anomaly::MalformedRosterEntry { key, .. } if key == "work_dir.main"
            )),
            "{bad:?}: {:?}",
            meta.anomalies()
        );
    }
    // A bare row (no `=`) is PRESENT-but-valueless, never inherited. It
    // reports ONLY its keyed verdict — no second MalformedLine that
    // would doubt the roster and steal the shared wording.
    let meta = Meta::parse("seat.main=lead\nwork_dir.main\n");
    assert_eq!(
        meta.roster()[0].work_dir,
        RecordedWorkDir::Invalid("no value")
    );
    assert!(
        meta.anomalies()
            .iter()
            .all(|a| !matches!(a, Anomaly::MalformedLine { .. })),
        "{:?}",
        meta.anomalies()
    );
    // A doubled row destroys trust in both.
    let meta = Meta::parse("seat.main=lead\nwork_dir.main=/a\nwork_dir.main=/b\n");
    assert_eq!(
        meta.roster()[0].work_dir,
        RecordedWorkDir::Invalid("named more than once")
    );
    assert!(
        meta.anomalies().iter().any(|a| matches!(
            a,
            Anomaly::DuplicateKey { key, .. } if key == "work_dir.main"
        )),
        "{:?}",
        meta.anomalies()
    );
}

#[test]
fn mixed_keyed_and_bare_seat_dir_rows_report_duplicate_without_doubting() {
    use super::{Anomaly, Meta, RecordedWorkDir};
    for text in [
        "seat.main=lead\nwork_dir.main=/a\nwork_dir.main\n",
        "seat.main=lead\nwork_dir.main\nwork_dir.main=/a\n",
        "seat.main=lead\nwork_dir.main\nwork_dir.main\n",
    ] {
        let meta = Meta::parse(text);
        assert_eq!(
            meta.roster()[0].work_dir,
            RecordedWorkDir::Invalid("named more than once"),
            "{text:?}"
        );
        assert!(
            meta.anomalies().iter().any(|a| matches!(
                a,
                Anomaly::DuplicateKey { key, .. } if key == "work_dir.main"
            )),
            "{text:?}: {:?}",
            meta.anomalies()
        );
        assert!(
            meta.anomalies()
                .iter()
                .all(|a| !crate::roster::roster_doubting(a)),
            "{text:?}: a seat-dir row must never doubt the roster"
        );
    }
}

#[test]
fn resolve_seat_dir_inherits_or_returns_recorded() {
    use super::{Meta, resolve_seat_dir};
    let meta = Meta::parse("work_dir=/session\nseat.main=lead\n");
    assert_eq!(resolve_seat_dir(&meta, "main"), Ok("/session".to_owned()));
    // An unknown slot FAILS CLOSED: absence means a known seat with no
    // row, never a typo inheriting the session dir.
    assert_eq!(
        resolve_seat_dir(&meta, "spawned.9"),
        Err("no seat is recorded for slot 'spawned.9' — \
             refusing a directory for an unknown seat."
            .to_owned())
    );
    let meta = Meta::parse("work_dir=/session\nseat.main=lead\nwork_dir.main=/w/t\n");
    assert_eq!(resolve_seat_dir(&meta, "main"), Ok("/w/t".to_owned()));
    // No session scalar either: the process default, never an error.
    let meta = Meta::parse("seat.main=lead\n");
    assert_eq!(resolve_seat_dir(&meta, "main"), Ok(".".to_owned()));
}

#[test]
fn resolve_seat_dir_refuses_invalid_with_the_owned_reason() {
    use super::{Meta, resolve_seat_dir};
    let meta = Meta::parse("work_dir=/session\nseat.main=lead\nwork_dir.main=relative\n");
    assert_eq!(
        resolve_seat_dir(&meta, "main"),
        Err(
            "work_dir.main is present but unusable (not an absolute path) — \
             restore the recorded path or retire the seat."
                .to_owned()
        )
    );
}

#[test]
fn named_conversations_reads_both_families_raw_in_file_order() {
    use super::named_conversations;
    const A: &str = "0199c0de-1234-4890-abcd-ef0123456789";
    const B: &str = "0199c0de-5678-4890-abcd-ef0123456789";
    let pair = |slot: &str, id: &str| (slot.to_owned(), id.to_owned());
    // Orphan slots, a doubled key, CRLF and a comma list: the parse would
    // drop or never reach each of them.
    let text = format!(
        "harness_session.spawned.9={A}\r\nharness_session.spawned.9={B}\n\
         harness_session_prior.worker.3=claude:{A},{B},codex:{A}\n"
    );
    assert_eq!(
        named_conversations(text.as_bytes()),
        [
            pair("spawned.9", A),
            pair("spawned.9", B),
            pair("worker.3", A),
            pair("worker.3", B),
            pair("worker.3", A),
        ]
    );
    // A hand edit in any case still names the lowercase id: bare, tagged,
    // and with the tag itself in capitals.
    let upper = A.to_ascii_uppercase();
    for element in [
        upper.clone(),
        format!("claude:{upper}"),
        format!("CLAUDE:{A}"),
        format!("Codex:{upper}"),
    ] {
        assert_eq!(
            named_conversations(format!("harness_session_prior.main={element}\n").as_bytes()),
            [pair("main", A)],
            "{element}"
        );
    }
    assert_eq!(
        named_conversations(format!("harness_session.main={upper}").as_bytes()),
        [pair("main", A)]
    );
}

#[test]
fn named_conversations_ignores_every_other_row_and_every_unusable_element() {
    use super::named_conversations;
    const A: &str = "0199c0de-1234-4890-abcd-ef0123456789";
    for text in [
        format!("goal={A}\nsession_id={A}\nwork_dir=/w/{A}\nseat.main={A}\n"),
        format!("harness_session_x.main={A}\nharness_session {A}\nharness_session.main\n"),
        "harness_session.main=pending\nharness_session_prior.main=,,junk,claude:\n".to_owned(),
        format!("harness_session.main={A},{A}\n"),
        String::new(),
    ] {
        assert_eq!(named_conversations(text.as_bytes()), [], "{text:?}");
    }
    // Bytes the parse would refuse outright still name what they spell.
    let mut bytes = format!("harness_session.main={A}\n").into_bytes();
    bytes.extend([0xff, b'\n']);
    assert_eq!(named_conversations(&bytes).len(), 1);
}

#[test]
fn raw_seat_work_dir_judges_bytes_before_any_rebuild() {
    use super::raw_seat_work_dir;
    assert_eq!(raw_seat_work_dir(b"seat.main=lead\n", "main"), Ok(None));
    assert_eq!(
        raw_seat_work_dir(b"work_dir.main=/w\n", "main"),
        Ok(Some("/w".to_owned()))
    );
    // CRLF: the carriage return is line ending, not value.
    assert_eq!(
        raw_seat_work_dir(b"work_dir.main=/w\r\n", "main"),
        Ok(Some("/w".to_owned()))
    );
    // The scalar and near-miss keys never match a slotted scan.
    assert_eq!(
        raw_seat_work_dir(b"work_dir=/s\nwork_dir.mainx=/x\n", "main"),
        Ok(None)
    );
    for (bytes, detail) in [
        (
            &b"work_dir.main=/a\nwork_dir.main=/b\n"[..],
            "named more than once",
        ),
        (&b"work_dir.main=\n"[..], "empty value"),
        (&b"work_dir.main\n"[..], "no value"),
        (&b"work_dir.main=relative\n"[..], "not an absolute path"),
        (&b"work_dir.main=/x/\x07/y\n"[..], "control characters"),
        (&b"work_dir.main=/x/\xff\n"[..], "not UTF-8"),
    ] {
        assert_eq!(
            raw_seat_work_dir(bytes, "main"),
            Err(format!(
                "work_dir.main is present but unusable ({detail}) — \
                 restore the recorded path or retire the seat."
            )),
            "{bytes:?}"
        );
    }
}

#[test]
fn effective_seat_dir_binds_raw_row_first_session_value_second() {
    use super::{SeatProvenance as P, effective_seat_dir as resolve};
    for (bytes, dir, prov) in [
        (&b"work_dir=/s\n"[..], "/s", P::Inherited),
        (&b"work_dir=/s\nwork_dir.main=/s\n"[..], "/s", P::Explicit),
        (&b"seat.main=lead\n"[..], "", P::Inherited),
    ] {
        assert_eq!(resolve(bytes, "main"), Ok((dir.to_owned(), prov)));
    }
    for bytes in [
        &b"work_dir=/s\nwork_dir.main=\n"[..],
        &b"work_dir=/s\nwork_dir.main=/a\nwork_dir.main=/b\n"[..],
        &b"work_dir=/s\nwork_dir.main=/x/\xff\n"[..],
    ] {
        assert!(resolve(bytes, "main").is_err(), "{bytes:?}");
    }
}

#[test]
fn token_only_names_explicit_and_nothing_else() {
    use super::{SeatProvenance as P, explicit_token_only as policy};
    assert!(policy(P::Explicit) && !policy(P::Inherited));
}

/// A scratch root, removed on drop.
struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ae-meta-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_voice_proof_belongs_to_the_current_launch_only() {
    use super::voice_proved;
    assert!(voice_proved(
        b"launch_id.main=tok\nvoice.main=tok\n",
        "main"
    ));
    for (meta, why) in [
        ("launch_id.main=tok\n", "no row"),
        ("launch_id.main=new\nvoice.main=old\n", "a stale launch"),
        (
            "launch_id.main=tok\nvoice.main=tok\nvoice.main=tok\n",
            "a repeated row",
        ),
        ("voice.main=\nlaunch_id.main=\n", "an empty launch id"),
        (
            "launch_id.main=tok\nvoice.worker.0=tok\n",
            "another slot's row",
        ),
        (
            "launch_id.main=tok\nlaunch_id.main=tok\nvoice.main=tok\n",
            "a repeated launch id",
        ),
    ] {
        assert!(!voice_proved(meta.as_bytes(), "main"), "{why}");
    }
}

#[test]
fn set_voice_writes_and_drops_the_row_only_for_the_current_launch() {
    use super::set_voice;
    let scratch = Scratch::new("voice-row");
    let path = scratch.0.join("meta");
    let read = || std::fs::read_to_string(&path).expect("meta");
    std::fs::write(
        &path,
        "seat.main=lead\nlaunch_id.main=tok\nvoice.main=old\n",
    )
    .expect("fixture meta");
    assert!(set_voice(&scratch.0, "main", "tok", true).expect("written"));
    assert_eq!(
        read(),
        "seat.main=lead\nlaunch_id.main=tok\nvoice.main=tok\n"
    );
    assert!(
        !set_voice(&scratch.0, "main", "older", true).expect("refused"),
        "a start the seat no longer runs writes nothing"
    );
    assert_eq!(
        read(),
        "seat.main=lead\nlaunch_id.main=tok\nvoice.main=tok\n"
    );
    assert!(set_voice(&scratch.0, "main", "tok", false).expect("dropped"));
    assert_eq!(read(), "seat.main=lead\nlaunch_id.main=tok\n");
}

#[test]
fn a_launch_owes_the_rules_update_only_until_its_stamp_or_claim_says_otherwise() {
    use super::rules_owed;
    let owed = |meta: &str, wanted: &str| rules_owed(meta.as_bytes(), "main", "tok", wanted);
    let launch = "launch_id.main=tok\n";
    // No stamp: the launch holds nothing, so rules are owed and `-` is not.
    assert!(owed(launch, "abc"));
    assert!(!owed(launch, "-"));
    // A stamp of this launch is what the seat holds.
    let held = format!("{launch}rules.main=abc\nrules_launch.main=tok\n");
    assert!(!owed(&held, "abc"));
    assert!(owed(&held, "def"));
    assert!(owed(&held, "-"));
    // A stamp of another launch holds nothing for this one.
    let other = format!("{launch}rules.main=abc\nrules_launch.main=old\n");
    assert!(owed(&other, "abc"));
    assert!(!owed(&other, "-"));
    // A launch stamp without its rules row holds nothing.
    assert!(!owed(&format!("{launch}rules_launch.main=tok\n"), "-"));
    // A claim of the same bytes blocks them. A claim of other bytes is what
    // the seat may hold, so even bytes the stamp already names are owed.
    let claimed = format!("{launch}rules_pending.main=tok:abc\n");
    assert!(!owed(&claimed, "abc"));
    assert!(owed(&claimed, "def"));
    assert!(owed(
        &format!("{launch}rules_pending.main=old:abc\n"),
        "abc"
    ));
    let diverged = format!("{held}rules_pending.main=tok:def\n");
    assert!(
        owed(&diverged, "abc"),
        "stamped abc, unconfirmed def, file back to abc"
    );
    assert!(!owed(&diverged, "def"));
    assert!(owed(&diverged, "-"));
    // A meta of another launch, or an empty launch id, owes nothing.
    assert!(!rules_owed(launch.as_bytes(), "main", "older", "abc"));
    assert!(!rules_owed(launch.as_bytes(), "main", "", "abc"));
    assert!(!rules_owed(
        b"launch_id.worker.0=tok\n",
        "main",
        "tok",
        "abc"
    ));
}

#[test]
fn the_rules_rows_are_claimed_stamped_and_released_only_for_the_current_launch() {
    use super::{claim_rules, release_rules, set_rules};
    let scratch = Scratch::new("rules-rows");
    let path = scratch.0.join("meta");
    let read = || std::fs::read_to_string(&path).expect("meta");
    std::fs::write(&path, "seat.main=lead\nlaunch_id.main=tok\n").expect("fixture meta");

    assert!(claim_rules(&scratch.0, "main", "tok", "abc").expect("claimed"));
    assert_eq!(
        read(),
        "seat.main=lead\nlaunch_id.main=tok\nrules_pending.main=tok:abc\n"
    );
    assert!(
        !claim_rules(&scratch.0, "main", "tok", "abc").expect("refused"),
        "the same bytes are claimed once"
    );
    assert!(
        !claim_rules(&scratch.0, "main", "older", "abc").expect("refused"),
        "a launch the seat no longer runs claims nothing"
    );
    // A release of other bytes or another launch keeps the claim.
    assert!(release_rules(&scratch.0, "main", "tok", "def").expect("held"));
    assert!(read().contains("rules_pending.main=tok:abc\n"));
    assert!(!release_rules(&scratch.0, "main", "older", "abc").expect("refused"));
    assert!(read().contains("rules_pending.main=tok:abc\n"));
    assert!(release_rules(&scratch.0, "main", "tok", "abc").expect("released"));
    assert_eq!(read(), "seat.main=lead\nlaunch_id.main=tok\n");

    // A claim and a landed stamp: the stamp clears the claim and ends the debt.
    assert!(claim_rules(&scratch.0, "main", "tok", "abc").expect("claimed"));
    assert!(set_rules(&scratch.0, "main", "tok", "abc").expect("stamped"));
    assert_eq!(
        read(),
        "seat.main=lead\nlaunch_id.main=tok\nrules.main=abc\nrules_launch.main=tok\n"
    );
    assert!(
        !claim_rules(&scratch.0, "main", "tok", "abc").expect("refused"),
        "the launch holds these bytes"
    );
    assert!(claim_rules(&scratch.0, "main", "tok", "-").expect("claimed"));
    assert!(
        !set_rules(&scratch.0, "main", "older", "-").expect("refused"),
        "a start the seat no longer runs stamps nothing"
    );
    assert!(read().contains("rules.main=abc\n"));
}

#[test]
fn a_claim_over_an_unsettled_one_keeps_what_that_turn_may_have_put_in_force() {
    use super::{claim_rules, release_rules, rules_owed, set_rules};
    let scratch = Scratch::new("rules-unsettled");
    let path = scratch.0.join("meta");
    let read = || std::fs::read_to_string(&path).expect("meta");
    std::fs::write(&path, "launch_id.main=tok\n").expect("fixture meta");
    assert!(set_rules(&scratch.0, "main", "tok", "abc").expect("stamped"));
    // def is claimed and its turn never settles: it may be in force.
    assert!(claim_rules(&scratch.0, "main", "tok", "def").expect("claimed"));
    // The owner restores abc: one corrective claim is granted over the old one.
    assert!(claim_rules(&scratch.0, "main", "tok", "abc").expect("claimed"));
    assert_eq!(
        read(),
        "launch_id.main=tok\nrules.main=def\nrules_launch.main=tok\nrules_pending.main=tok:abc\n"
    );
    // Refused before submit: the claim goes, the debt stays.
    assert!(release_rules(&scratch.0, "main", "tok", "abc").expect("released"));
    assert!(rules_owed(read().as_bytes(), "main", "tok", "abc"));
    assert!(!rules_owed(read().as_bytes(), "main", "tok", "def"));
    // The corrective turn lands: nothing is owed.
    assert!(claim_rules(&scratch.0, "main", "tok", "abc").expect("claimed"));
    assert!(set_rules(&scratch.0, "main", "tok", "abc").expect("stamped"));
    assert!(!rules_owed(read().as_bytes(), "main", "tok", "abc"));
}

#[test]
fn provenance_follows_the_row_never_the_value() {
    use super::{SeatProvenance, select_seat_target};
    let session = std::path::PathBuf::from("/session");
    // Absence inherits.
    let inherited = select_seat_target(None, session.clone());
    assert_eq!(inherited.provenance, SeatProvenance::Inherited);
    assert_eq!(inherited.canonical, session);
    // A recorded path is explicit — even textually equal to the default.
    let explicit = select_seat_target(Some(std::path::PathBuf::from("/session")), session.clone());
    assert_eq!(explicit.provenance, SeatProvenance::Explicit);
    assert_eq!(explicit.canonical, session);
}

#[test]
fn containment_compares_components_never_spellings() {
    use super::contained_in;
    use std::path::Path;
    // At the root and under it.
    assert!(contained_in(Path::new("/ae"), Path::new("/ae")));
    assert!(contained_in(Path::new("/ae/sessions/x"), Path::new("/ae")));
    // Siblings, parents and suffix collisions are outside.
    assert!(!contained_in(Path::new("/ae2"), Path::new("/ae")));
    assert!(!contained_in(Path::new("/ae"), Path::new("/ae/sessions")));
    assert!(!contained_in(Path::new("/other"), Path::new("/ae")));
}

#[test]
fn the_typed_resolver_shares_the_string_wordings() {
    use super::{Meta, SeatProvenance, resolve_seat_target};
    let session = std::path::PathBuf::from("/session");
    // Unknown slot: the one unknown-seat wording.
    let meta = Meta::parse("seat.main=lead\n");
    assert_eq!(
        resolve_seat_target(&meta, "worker.9", session.clone()),
        Err(
            "no seat is recorded for slot 'worker.9' — refusing a directory for an unknown seat."
                .to_owned()
        )
    );
    // Missing row inherits with the Inherited tag.
    let target = resolve_seat_target(&meta, "main", session.clone()).unwrap();
    assert_eq!(target.provenance, SeatProvenance::Inherited);
    assert_eq!(target.canonical, session);
    // Recorded row carries through with the Explicit tag.
    let meta = Meta::parse("seat.main=lead\nwork_dir.main=/w/target\n");
    let target = resolve_seat_target(&meta, "main", session).unwrap();
    assert_eq!(target.provenance, SeatProvenance::Explicit);
    assert_eq!(target.canonical, std::path::PathBuf::from("/w/target"));
    // Unusable row refuses with the shared row wording.
    let meta = Meta::parse("seat.main=lead\nwork_dir.main=\n");
    assert!(
        resolve_seat_target(&meta, "main", std::path::PathBuf::from("/s"))
            .unwrap_err()
            .starts_with("work_dir.main is present but unusable")
    );
}

#[test]
fn record_refuses_non_local_legacy_and_unprovable_before_any_write() {
    use super::{Meta, record_seat_target};
    let scratch = Scratch::new("record");
    let state = scratch.0.join("state");
    std::fs::create_dir(&state).unwrap();
    let target = scratch.0.join("target");
    std::fs::create_dir(&target).unwrap();
    // Managed mode refuses.
    let meta = Meta::parse("mode=git\nseat.spawned.0=scout\n");
    assert_eq!(
        record_seat_target(&meta, "spawned.0", "/x", &state, &scratch.0),
        Err(
            "explicit seat targets record on local sessions only — this session's mode is 'git'."
                .to_owned()
        )
    );
    // Missing mode refuses.
    let meta = Meta::parse("seat.spawned.0=scout\n");
    assert!(
        record_seat_target(&meta, "spawned.0", "/x", &state, &scratch.0)
            .unwrap_err()
            .contains("records no mode")
    );
    // Legacy v1 rows refuse.
    let meta = Meta::parse("mode=local\nagent.main=fable5:lead\nseat.spawned.0=scout\n");
    assert!(
        record_seat_target(
            &meta,
            "spawned.0",
            target.to_str().unwrap(),
            &state,
            &scratch.0
        )
        .unwrap_err()
        .contains("legacy agent.<slot> row")
    );
    // A file is not a target.
    let file = scratch.0.join("file");
    std::fs::write(&file, "x").unwrap();
    let meta = Meta::parse("mode=local\nseat.spawned.0=scout\n");
    assert!(
        record_seat_target(
            &meta,
            "spawned.0",
            file.to_str().unwrap(),
            &state,
            &scratch.0
        )
        .unwrap_err()
        .contains("is not a directory")
    );
    // A missing target refuses as absent.
    assert!(
        record_seat_target(
            &meta,
            "spawned.0",
            scratch.0.join("missing").to_str().unwrap(),
            &state,
            &scratch.0
        )
        .unwrap_err()
        .contains("is not there")
    );
    // A good target records its canonical spelling.
    let stored = record_seat_target(
        &meta,
        "spawned.0",
        target.to_str().unwrap(),
        &state,
        &scratch.0,
    )
    .unwrap();
    assert!(std::path::Path::new(&stored).is_absolute(), "{stored}");
    // A relative dir joins the INVOKER cwd, not the session.
    let stored = record_seat_target(&meta, "spawned.0", "target", &state, &scratch.0).unwrap();
    assert!(stored.ends_with("target"), "{stored}");
}

#[test]
fn record_containment_binds_explicit_targets_to_outside_ae_state() {
    use super::{Meta, record_seat_target};
    let scratch = Scratch::new("contain");
    let state = scratch.0.join("state");
    std::fs::create_dir_all(state.join("sessions")).unwrap();
    let meta = Meta::parse("mode=local\nseat.spawned.0=scout\n");
    // At the root and under it refuse.
    for target in [state.clone(), state.join("sessions")] {
        assert!(
            record_seat_target(
                &meta,
                "spawned.0",
                target.to_str().unwrap(),
                &state,
                &scratch.0
            )
            .unwrap_err()
            .contains("outside ae state"),
            "{target:?}"
        );
    }
    // A suffix collision is outside and passes.
    let outside = scratch.0.join("state2");
    std::fs::create_dir(&outside).unwrap();
    assert!(
        record_seat_target(
            &meta,
            "spawned.0",
            outside.to_str().unwrap(),
            &state,
            &scratch.0
        )
        .is_ok()
    );
    // Absent origin .ae: no legacy subtree, ordinary targets pass.
    let origin = scratch.0.join("origin");
    std::fs::create_dir(&origin).unwrap();
    let meta = Meta::parse(&format!(
        "mode=local\norigin={}\nseat.spawned.0=scout\n",
        origin.display()
    ));
    assert!(
        record_seat_target(
            &meta,
            "spawned.0",
            outside.to_str().unwrap(),
            &state,
            &scratch.0
        )
        .is_ok()
    );
    // Present origin .ae contains.
    let ae = origin.join(".ae");
    std::fs::create_dir(&ae).unwrap();
    assert!(
        record_seat_target(&meta, "spawned.0", ae.to_str().unwrap(), &state, &scratch.0)
            .unwrap_err()
            .contains("origin .ae dir")
    );
    // Dangling origin .ae refuses as present-invalid, never absence.
    let origin2 = scratch.0.join("origin2");
    std::fs::create_dir(&origin2).unwrap();
    std::os::unix::fs::symlink(origin2.join("gone"), origin2.join(".ae")).unwrap();
    let meta = Meta::parse(&format!(
        "mode=local\norigin={}\nseat.spawned.0=scout\n",
        origin2.display()
    ));
    assert!(
        record_seat_target(
            &meta,
            "spawned.0",
            outside.to_str().unwrap(),
            &state,
            &scratch.0
        )
        .unwrap_err()
        .contains("present but unusable")
    );
}

#[test]
fn a_non_utf8_canonical_is_no_row_value() {
    use super::canonical_row_value;
    use std::os::unix::ffi::OsStrExt as _;
    // Pure over the path: no filesystem, so this runs on every platform
    // even where no such name can exist on disk.
    let weird = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/w/we\xffird"));
    assert_eq!(
        canonical_row_value("main", weird),
        Err("work_dir.main is present but unusable (not UTF-8) — \
             restore the recorded path or retire the seat."
            .to_owned())
    );
    assert_eq!(
        canonical_row_value("main", std::path::Path::new("/w/ok")),
        Ok("/w/ok".to_owned())
    );
}

#[test]
fn record_containment_follows_a_symlinked_origin_ae() {
    use super::{Meta, record_seat_target};
    let scratch = Scratch::new("symae");
    let state = scratch.0.join("state");
    std::fs::create_dir(&state).unwrap();
    let origin = scratch.0.join("origin");
    std::fs::create_dir(&origin).unwrap();
    let real_ae = scratch.0.join("real-ae");
    std::fs::create_dir(&real_ae).unwrap();
    std::os::unix::fs::symlink(&real_ae, origin.join(".ae")).unwrap();
    let meta = Meta::parse(&format!(
        "mode=local\norigin={}\nseat.spawned.0=scout\n",
        origin.display()
    ));
    let record = |target: &std::path::Path| {
        record_seat_target(
            &meta,
            "spawned.0",
            target.to_str().unwrap(),
            &state,
            &scratch.0,
        )
    };
    // Under the RESOLVED root: refuses as origin .ae.
    let under = real_ae.join("sub");
    std::fs::create_dir(&under).unwrap();
    assert!(record(&under).unwrap_err().contains("origin .ae dir"));
    // The symlinked spelling itself is contained too.
    assert!(
        record(&origin.join(".ae"))
            .unwrap_err()
            .contains("origin .ae dir")
    );
    // Elsewhere passes.
    let outside = scratch.0.join("outside");
    std::fs::create_dir(&outside).unwrap();
    assert!(record(&outside).is_ok());
}

#[test]
fn record_refuses_empty_input_before_any_filesystem_read() {
    use super::{Meta, record_seat_target};
    // A bad state root would refuse first if empty were not checked
    // before every door read; the empty wording winning proves the
    // boundary. Pure over the meta: nothing is written, ever.
    let meta = Meta::parse("mode=local\nseat.spawned.0=scout\n");
    let text = "mode=local\nseat.spawned.0=scout\n";
    assert_eq!(
        record_seat_target(
            &meta,
            "spawned.0",
            "",
            std::path::Path::new("/no/such/state"),
            std::path::Path::new("/no/such/cwd"),
        ),
        Err(
            "work_dir.spawned.0 is present but unusable (empty value) — \
             restore the recorded path or retire the seat."
                .to_owned()
        )
    );
    assert_eq!(Meta::parse(text).anomalies(), meta.anomalies());
}

#[test]
fn record_refuses_a_proven_but_non_utf8_destination_before_conversion() {
    use super::{Meta, record_seat_target};
    use std::os::unix::ffi::OsStrExt as _;
    let scratch = Scratch::new("nonutf8");
    let state = scratch.0.join("state");
    std::fs::create_dir(&state).unwrap();
    // UTF-8 spelling resolving to a non-UTF8 directory: the door proves
    // the place, but no row value may be produced from it.
    let weird = scratch.0.join(std::ffi::OsStr::from_bytes(b"we\xffird"));
    match std::fs::create_dir(&weird) {
        Ok(()) => {}
        #[cfg(target_os = "macos")]
        Err(error) if error.raw_os_error() == Some(92) => {
            // APFS cannot name a non-UTF8 directory (EILSEQ 92): no
            // record path can meet one here. The pure pin above carries
            // the policy; a Linux run covers this wiring.
            return;
        }
        Err(error) => panic!("non-UTF8 fixture failed unexpectedly: {error:?}"),
    }
    let link = scratch.0.join("link");
    std::os::unix::fs::symlink(&weird, &link).unwrap();
    let meta = Meta::parse("mode=local\nseat.spawned.0=scout\n");
    assert_eq!(
        record_seat_target(
            &meta,
            "spawned.0",
            link.to_str().unwrap(),
            &state,
            &scratch.0
        ),
        Err("work_dir.spawned.0 is present but unusable (not UTF-8) — \
             restore the recorded path or retire the seat."
            .to_owned())
    );
}

#[test]
fn use_re_proves_the_stored_path_and_refuses_a_moved_destination() {
    use super::{SeatProvenance, SeatTarget, check_seat_target_use};
    let scratch = Scratch::new("use");
    let real = scratch.0.join("real");
    std::fs::create_dir(&real).unwrap();
    let canonical = crate::doors::canonical_strict_dir(&real).unwrap();
    let target = SeatTarget {
        canonical: canonical.clone(),
        provenance: SeatProvenance::Explicit,
    };
    // Unmoved: passes.
    assert_eq!(check_seat_target_use("main", &target), Ok(()));
    // Deleted: gone.
    std::fs::remove_dir(&real).unwrap();
    assert!(
        check_seat_target_use("main", &target)
            .unwrap_err()
            .contains("recorded target gone")
    );
    // Replaced by a file at the same path: no longer a directory.
    std::fs::write(&real, "x").unwrap();
    assert!(
        check_seat_target_use("main", &target)
            .unwrap_err()
            .contains("no longer a directory")
    );
    // Stored path swapped to another destination: the re-resolved
    // canonical no longer equals the stored one, so use refuses rather
    // than following into the surprise target.
    std::fs::remove_file(&real).unwrap();
    let elsewhere = scratch.0.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &real).unwrap();
    assert!(
        check_seat_target_use("main", &target)
            .unwrap_err()
            .contains("destination changed")
    );
}

#[test]
fn pane_start_inherits_verbatim_and_proves_explicit_rows() {
    use super::{Meta, checked_pane_start_dir};
    let scratch = Scratch::new("pane");
    let target = scratch.0.join("target");
    std::fs::create_dir(&target).unwrap();
    let canonical = crate::doors::canonical_strict_dir(&target).unwrap();
    let session = scratch.0.join("session");
    std::fs::create_dir(&session).unwrap();
    let session_canonical = crate::doors::canonical_strict_dir(&session).unwrap();
    // Missing row: the proven session spelling passes through
    // byte-identical — same text back, not the canonical form.
    let meta = Meta::parse("seat.main=lead\nwork_dir=/session\n");
    let spelling = session.to_str().unwrap().to_owned();
    assert_eq!(
        checked_pane_start_dir(&meta, "main", &spelling, session_canonical.clone()),
        Ok(spelling)
    );
    // Explicit row: proven and returned canonical. The row carries the
    // canonical spelling, as the record helper stores it.
    let meta = Meta::parse(&format!(
        "seat.main=lead\nwork_dir.main={}\n",
        canonical.display()
    ));
    assert_eq!(
        checked_pane_start_dir(&meta, "main", "/session", session_canonical.clone()),
        Ok(canonical.display().to_string())
    );
    // Unusable row: the shared wording.
    let meta = Meta::parse("seat.main=lead\nwork_dir.main=\n");
    assert!(
        checked_pane_start_dir(&meta, "main", "/session", session_canonical)
            .unwrap_err()
            .starts_with("work_dir.main is present but unusable")
    );
    // Unknown slot refuses.
    let meta = Meta::parse("seat.main=lead\n");
    assert!(
        checked_pane_start_dir(
            &meta,
            "worker.9",
            "/session",
            std::path::PathBuf::from("/s")
        )
        .unwrap_err()
        .contains("unknown seat")
    );
}

#[test]
fn pane_start_re_proves_an_inherited_session_dir_with_its_own_wording() {
    use super::{Meta, checked_pane_start_dir};
    let scratch = Scratch::new("inherit");
    let meta = Meta::parse("seat.main=lead\nwork_dir=/session\n");
    // Gone: names the session dir and its remedy — no row, no retire.
    let gone = scratch.0.join("gone");
    let err = checked_pane_start_dir(
        &meta,
        "main",
        gone.to_str().unwrap(),
        std::path::PathBuf::from("/held"),
    )
    .unwrap_err();
    assert!(
        err.contains("session directory") && err.contains("is gone"),
        "{err}"
    );
    assert!(!err.contains("retire the seat"), "{err}");
    // Replaced by a file: same provenance-correct shape.
    let file = scratch.0.join("file");
    std::fs::write(&file, "x").unwrap();
    let held = crate::doors::canonical_strict_dir(&scratch.0).unwrap();
    let err = checked_pane_start_dir(&meta, "main", file.to_str().unwrap(), held).unwrap_err();
    assert!(
        err.contains("session directory") && err.contains("is not a directory"),
        "{err}"
    );
    // Same path, other directory: a DIRECT path replaced by a symlink
    // elsewhere — no alias in the baseline, so this is distinct from
    // the alias-retarget pin below.
    let swap = scratch.0.join("swap");
    std::fs::create_dir(&swap).unwrap();
    let held = crate::doors::canonical_strict_dir(&swap).unwrap();
    let elsewhere = scratch.0.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::remove_dir(&swap).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &swap).unwrap();
    let err = checked_pane_start_dir(&meta, "main", swap.to_str().unwrap(), held).unwrap_err();
    assert!(
        err.contains("no longer resolves to its recorded place"),
        "{err}"
    );
}

#[test]
fn pane_start_checks_the_returned_spelling_not_just_the_baseline() {
    use super::{Meta, checked_pane_start_dir};
    // Alias A→real1 is the baseline; retargeting A→real2 while real1
    // lives must refuse: checking the held canonical alone would pass
    // while the pane entered real2.
    let scratch = Scratch::new("aliascheck");
    let real1 = scratch.0.join("real1");
    let real2 = scratch.0.join("real2");
    std::fs::create_dir(&real1).unwrap();
    std::fs::create_dir(&real2).unwrap();
    let alias = scratch.0.join("a");
    std::os::unix::fs::symlink(&real1, &alias).unwrap();
    let held = crate::doors::canonical_strict_dir(&alias).unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&real2, &alias).unwrap();
    let meta = Meta::parse("seat.main=lead\nwork_dir=/session\n");
    let err = checked_pane_start_dir(&meta, "main", alias.to_str().unwrap(), held).unwrap_err();
    assert!(
        err.contains("no longer resolves to its recorded place"),
        "{err}"
    );
}

// B2-spawn U1: omission is not a target and proves nothing.
#[test]
fn plan_spawn_target_omitted_means_no_explicit_target() {
    use super::plan_spawn_target;
    use std::path::Path;
    let root = Path::new("/state");
    assert_eq!(plan_spawn_target(None, Some(root)), Ok(None));
    // None skips even the state-root proof: nothing to contain.
    assert_eq!(plan_spawn_target(None, None), Ok(None));
}

// B2-spawn U2: a non-UTF8 spelling refuses before any door read. Pure:
// no fixture directory exists, so a door touch would fail, not pass.
#[test]
fn plan_spawn_target_refuses_a_non_utf8_spelling_up_front() {
    use super::plan_spawn_target;
    use std::os::unix::ffi::OsStrExt as _;
    let weird = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/w/we\xffird"));
    let root = std::path::Path::new("/state");
    assert_eq!(
        plan_spawn_target(Some(weird), Some(root)),
        Err("the spelled target \"/w/we\\xFFird\" is not UTF-8 — \
             explicit seat targets must be UTF-8."
            .to_owned())
    );
}

// B2-spawn U3: Some without a state root cannot prove containment.
#[test]
fn plan_spawn_target_refuses_some_without_a_state_root() {
    use super::plan_spawn_target;
    use std::path::Path;
    assert_eq!(
        plan_spawn_target(Some(Path::new("/w/t")), None),
        Err("no ae state root is available — an explicit target cannot \
             prove containment."
            .to_owned())
    );
}

// B2-spawn U11: the explicit-row selector + JIT use the recorded place.
#[test]
fn explicit_jit_starts_from_the_recorded_place_or_refuses() {
    use super::{Meta, checked_explicit_pane_start_dir, explicit_seat_row};
    let scratch = Scratch::new("explicit-jit");
    let target = scratch.0.join("repo");
    std::fs::create_dir(&target).unwrap();
    let canonical = std::fs::canonicalize(&target).unwrap();
    let meta = Meta::parse(&format!(
        "mode=local\nseat.spawned.0=scout\nwork_dir.spawned.0={}\n",
        canonical.display()
    ));
    assert_eq!(explicit_seat_row(&meta, "spawned.0"), Ok(canonical.clone()));
    assert_eq!(
        checked_explicit_pane_start_dir(&meta, "spawned.0"),
        Ok(canonical.display().to_string())
    );
    // The recorded node removed, meta unchanged: the JIT refuses with
    // the shared row wording instead of following the ghost.
    std::fs::remove_dir(&target).unwrap();
    assert_eq!(
        checked_explicit_pane_start_dir(&meta, "spawned.0"),
        Err(
            "work_dir.spawned.0 is present but unusable (recorded target \
             gone) — restore the recorded path or retire the seat."
                .to_owned()
        )
    );
    // No row is a refusal, never an inheritance: the explicit JIT must
    // not start a seat whose target was never recorded.
    let bare = Meta::parse("mode=local\nseat.spawned.0=scout\n");
    assert_eq!(
        explicit_seat_row(&bare, "spawned.0"),
        Err("no work_dir.spawned.0 row is recorded — the seat has no \
             explicit target."
            .to_owned())
    );
    // A present-but-unusable row refuses with its owned reason.
    let bad = Meta::parse("mode=local\nseat.spawned.0=scout\nwork_dir.spawned.0=relative\n");
    assert_eq!(
        explicit_seat_row(&bad, "spawned.0"),
        Err(
            "work_dir.spawned.0 is present but unusable (not an absolute \
             path) — restore the recorded path or retire the seat."
                .to_owned()
        )
    );
}

#[cfg(test)]
mod keepconv_spec {
    #[test]
    fn kept_replacement_preserves_conversation_store_floor_and_old_priors_only() {
        let text = "seat.main=lead\nprofile.main=old\nagent_bin.main=claude\nclient.main=override\nharness_session.main=22222222-2222-4222-8222-222222222222\ncapture_floor.main=100\nconfig_home.main=implicit:/store\nconfig_home_base.main=/base\nharness_session_prior.main=codex:11111111-1111-4111-8111-111111111111\nobserved_model.main=Opus\nobserved_model_pin.main=opus\nlaunch_time.main=111\neffort.main=damaged\n";
        let actual = super::super::reseated(
            text,
            "main",
            &super::super::SeatMove {
                tier: None,
                profile: "new",
                binary: "claude",
                launch_id: "new-launch",
                orchestrator_continuation: false,
                conversation: super::super::Conversation::Kept,
                pair: None,
            },
        );
        for line in [
            "profile.main=new",
            "agent_bin.main=claude",
            "launch_id.main=new-launch",
            "harness_session.main=22222222-2222-4222-8222-222222222222",
            "capture_floor.main=100",
            "config_home.main=implicit:/store",
            "config_home_base.main=/base",
            "harness_session_prior.main=codex:11111111-1111-4111-8111-111111111111",
        ] {
            assert!(
                actual.lines().any(|got| got == line),
                "required row {line}: {actual}"
            );
        }
        for prefix in [
            "client.main=",
            "observed_model.main=",
            "observed_model_pin.main=",
            "launch_time.main=",
            "effort.main=",
        ] {
            assert!(
                !actual.lines().any(|got| got.starts_with(prefix)),
                "stale row {prefix}: {actual}"
            );
        }
    }
}

/// The `tier.<slot>` row: absent, one valid row, and every damage shape the
/// seat's start refuses (another value, a bare row, a duplicate), read from
/// the raw bytes and through the parse alike; another slot's row and a longer
/// key are not this seat's.
#[test]
fn the_tier_row_reads_one_valid_row_and_names_every_damage() {
    use super::{Meta, Tier, raw_seat_tier, tier_claims};
    let read = |text: &str| {
        let raw = raw_seat_tier(text.as_bytes(), "main");
        assert_eq!(Meta::parse(text).tier("main"), raw, "{text:?}");
        raw
    };
    assert_eq!(read("seat.main=lead\n"), Ok(None));
    assert_eq!(read("tier.main=fast\n"), Ok(Some(Tier::Fast)));
    assert_eq!(read("tier.main=standard\n"), Ok(Some(Tier::Standard)));
    assert_eq!(read("tier.worker.0=fast\ntier.mainx=fast\n"), Ok(None));
    for (text, why) in [
        ("tier.main=sprint\n", "not fast or standard"),
        ("tier.main=FAST\n", "not fast or standard"),
        ("tier.main\n", "no value"),
        ("tier.main=fast\ntier.main=fast\n", "more than once"),
        ("tier.main=fast\ntier.main=standard\n", "more than once"),
    ] {
        let refused = read(text).unwrap_err();
        assert!(
            refused.contains("tier.main") && refused.contains(why),
            "{text:?}: {refused}"
        );
    }
    assert_eq!(
        tier_claims(
            b"tier.main=fast\ntier.mainx=x\ntier.main\nseat.main=a\n",
            "main"
        ),
        [&b"tier.main=fast"[..], &b"tier.main"[..]]
    );
}

/// A move with a tier writes exactly that one row; a move without one keeps
/// whatever row the seat recorded.
#[test]
fn a_reseat_writes_its_tier_row_and_keeps_the_row_otherwise() {
    use super::Tier;
    const NEW: &str = "22222222-2222-4222-8222-222222222222";
    let recorded = format!("{}tier.main=fast\n", seated());
    let kept = super::reseated(&recorded, "main", &moving_to("lunam", "codex", NEW));
    assert_eq!(kept.matches("tier.main=").count(), 1, "{kept}");
    assert!(kept.contains("tier.main=fast\n"), "{kept}");
    let mut to_standard = moving_to("lunam", "codex", NEW);
    to_standard.tier = Some(Tier::Standard);
    let moved = super::reseated(&recorded, "main", &to_standard);
    assert_eq!(moved.matches("tier.main=").count(), 1, "{moved}");
    assert!(moved.contains("tier.main=standard\n"), "{moved}");
}

#[test]
fn set_instructions_writes_and_drops_the_row_only_for_the_current_launch() {
    use super::set_instructions;
    let scratch = Scratch::new("instructions-row");
    let path = scratch.0.join("meta");
    let read = || std::fs::read_to_string(&path).expect("meta");
    let held = "a".repeat(64);
    std::fs::write(
        &path,
        "seat.main=lead\nlaunch_id.main=tok\ninstructions.main=old:x\n",
    )
    .expect("fixture meta");
    assert!(set_instructions(&scratch.0, "main", "tok", Some(&held)).expect("written"));
    assert_eq!(
        read(),
        format!("seat.main=lead\nlaunch_id.main=tok\ninstructions.main=tok:{held}\n")
    );
    assert!(
        !set_instructions(&scratch.0, "main", "older", None).expect("refused"),
        "a start the seat no longer runs writes nothing"
    );
    assert!(read().contains(&format!("instructions.main=tok:{held}\n")));
    assert!(set_instructions(&scratch.0, "main", "tok", None).expect("dropped"));
    assert_eq!(read(), "seat.main=lead\nlaunch_id.main=tok\n");
    // A damaged row: a repeat, a bare and a CR-ended bare claim. One start
    // leaves exactly its own row, which the reader then holds.
    std::fs::write(
        &path,
        format!(
            "seat.main=lead\ninstructions.main=tok:{held}\nlaunch_id.main=tok\ninstructions.main=tok:{held}\ninstructions.main\ninstructions.main\r\n"
        ),
    )
    .expect("damaged meta");
    assert_eq!(
        super::instructions_held(read().as_bytes(), "main", "tok"),
        None
    );
    assert!(set_instructions(&scratch.0, "main", "tok", Some(&held)).expect("repaired"));
    assert_eq!(
        read(),
        format!("seat.main=lead\nlaunch_id.main=tok\ninstructions.main=tok:{held}\n")
    );
    assert_eq!(
        super::instructions_held(read().as_bytes(), "main", "tok"),
        Some(held.as_str())
    );
}

#[test]
fn only_one_launch_bound_sha256_row_holds_instructions() {
    use super::instructions_held;
    let sum = "0123456789abcdef".repeat(4);
    let held =
        |meta: &str| instructions_held(meta.as_bytes(), "worker.1", "tok").map(str::to_owned);
    let launch = "launch_id.worker.1=tok\n";
    assert_eq!(
        held(&format!("{launch}instructions.worker.1=tok:{sum}\n")),
        Some(sum.clone())
    );
    for (meta, why) in [
        (String::new(), "no rows"),
        (launch.to_owned(), "no fingerprint row"),
        (
            format!("{launch}instructions.worker.1=old:{sum}\n"),
            "another launch",
        ),
        (
            format!("instructions.worker.1=tok:{sum}\n"),
            "no launch row",
        ),
        (
            format!("{launch}launch_id.worker.1=tok\ninstructions.worker.1=tok:{sum}\n"),
            "a repeated launch row",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{sum}\ninstructions.worker.1=tok:{sum}\n"),
            "a repeated fingerprint row",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{}\n", sum.to_uppercase()),
            "uppercase hex",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{}\n", &sum[1..]),
            "63 digits",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{sum}0\n"),
            "65 digits",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{}g\n", &sum[1..]),
            "a non-hex digit",
        ),
        (
            format!("{launch}instructions.worker.1=tok\n"),
            "no separator",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{sum}\ninstructions.worker.1\n"),
            "a valid row beside a bare claim",
        ),
        (
            format!("{launch}instructions.worker.1\r\ninstructions.worker.1=tok:{sum}\n"),
            "a CR-ended bare claim beside a valid row",
        ),
        (
            format!("{launch}launch_id.worker.1\ninstructions.worker.1=tok:{sum}\n"),
            "a bare launch claim beside the launch row",
        ),
        (
            format!("{launch}instructions.worker.1=tok:{sum}\r\n"),
            "a CR-ended fingerprint",
        ),
    ] {
        assert_eq!(held(&meta), None, "{why}");
    }
    assert_eq!(
        instructions_held(
            format!("launch_id.worker.1=\ninstructions.worker.1=:{sum}\n").as_bytes(),
            "worker.1",
            ""
        ),
        None,
        "an empty launch id holds nothing"
    );
}

#[test]
fn a_cr_ended_pending_row_of_another_launch_is_damaged_and_fails_closed() {
    use super::{
        claim_instructions, instructions_owed, instructions_uncertain, instructions_unsettled,
    };
    let wanted = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let older = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let meta =
        format!("seat.main=lead\nlaunch_id.main=tok\ninstructions_pending.main=older:{older}\r\n");
    let bytes = meta.as_bytes();
    assert!(
        !instructions_owed(bytes, "main", "tok", wanted),
        "a damaged record owes nothing"
    );
    assert!(instructions_unsettled(bytes, "main", "tok", wanted));
    assert!(instructions_uncertain(bytes, "main", "tok"));
    let scratch = Scratch::new("cr-pending");
    std::fs::write(scratch.0.join("meta"), &meta).expect("the damaged fixture meta");
    for behind in [false, true] {
        assert!(
            !claim_instructions(&scratch.0, "main", "tok", wanted, behind).expect("the claim"),
            "a damaged record is never claimed over (charter behind: {behind})"
        );
    }
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("meta")).expect("the meta"),
        meta,
        "the damaged row stays byte for byte"
    );
}

#[test]
fn the_layout_is_its_one_row_and_a_repeated_row_names_none() {
    let layout = |text: &str| super::Meta::parse(text).layout().map(str::to_owned);
    assert_eq!(
        layout("session=s\nlayout=lead-pair\n").as_deref(),
        Some("lead-pair")
    );
    assert_eq!(layout("layout=vertical\r\n").as_deref(), Some("vertical"));
    assert_eq!(layout("session=s\n"), None);
    for repeated in [
        "layout=lead-pair\nlayout=lead-pair\n",
        "layout=vertical\nlayout=lead-pair\n",
        "layout=lead-pair\nlayout=vertical\nlayout=lead-pair\n",
    ] {
        assert_eq!(layout(repeated), None, "{repeated:?}");
    }
}

#[path = "instructions_pending_spec.rs"]
mod instructions_pending_spec;
