//! Plan items U1 (owner record), U2 (intent read/rewrite), and U6 (shared config lock).

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use super::super::{config_write_lock, intent, owner};
use super::{BASE_TIME, ScratchDir, read_text};

fn sample_owner() -> owner::Owner {
    owner::Owner {
        socket: "/tmp/ae-t5a-sample/s".to_owned(),
        server_pid: 123,
        server_start: u64::try_from(BASE_TIME).expect("non-negative base time"),
        pid: 456,
        identity: "MonDec211011122026".to_owned(),
        stamp: "0199c0de-1111-4890-abcd-ef0123456789".to_owned(),
        version: "2026.12.92".to_owned(),
    }
}

/// Plan item U1: `owner::render` and `owner::parse` round-trip and reject out-of-grammar `Owner` structs.
#[test]
fn u1_owner_render_and_parse_round_trip() {
    let valid = sample_owner();
    let rendered = owner::render(&valid).expect("valid owner renders");
    assert!(rendered.len() <= owner::CAP);
    assert_eq!(owner::parse(rendered.as_bytes()), Some(valid.clone()));

    let bad_owners = [
        owner::Owner {
            socket: "rel/sock".to_owned(),
            ..valid.clone()
        },
        owner::Owner {
            socket: format!("/{}", "a".repeat(128)),
            ..valid.clone()
        },
        owner::Owner {
            socket: "/tmp/a\tb".to_owned(),
            ..valid.clone()
        },
        owner::Owner {
            server_pid: 0,
            ..valid.clone()
        },
        owner::Owner {
            pid: 0,
            ..valid.clone()
        },
        owner::Owner {
            identity: String::new(),
            ..valid.clone()
        },
        owner::Owner {
            identity: "A".repeat(65),
            ..valid.clone()
        },
        owner::Owner {
            stamp: "0199C0DE-1111-4890-ABCD-EF0123456789".to_owned(),
            ..valid.clone()
        },
        owner::Owner {
            version: "v/1".to_owned(),
            ..valid
        },
    ];
    for bad in bad_owners {
        assert_eq!(owner::render(&bad), None, "bad owner must not render");
    }
}

/// Plan item U1: `owner::parse` rejects raw malformed field variants, caps, and line endings.
#[test]
fn u1_owner_parse_rejects_raw_malformed_fields() {
    let rendered = owner::render(&sample_owner()).expect("valid owner renders");
    let long_sock = format!("/{}", "a".repeat(128));
    let long_id = "A".repeat(65);
    let long_ver = "1".repeat(33);
    let cap_plus_one = format!(
        "v1\t/{}\t1\t1\t1\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n",
        "x".repeat(owner::CAP)
    );
    let raw_malformed = [
        String::new(),
        "v1\t/tmp/s\n".to_owned(),
        format!("{rendered}{rendered}"),
        rendered.replace('\n', "\r\n"),
        rendered.trim_end_matches('\n').to_owned(),
        cap_plus_one,
        "v2\t/tmp/s\t123\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
            .to_owned(),
        "v1\trel/sock\t123\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
            .to_owned(),
        format!(
            "v1\t{long_sock}\t123\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
        ),
        "v1\t/tmp/s\t0\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
            .to_owned(),
        "v1\t/tmp/s\tabc\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
            .to_owned(),
        "v1\t/tmp/s\t123\tbad\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n".to_owned(),
        "v1\t/tmp/s\t123\t1797768000\t0\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
            .to_owned(),
        "v1\t/tmp/s\t123\t1797768000\t456\tbad id\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
            .to_owned(),
        format!(
            "v1\t/tmp/s\t123\t1797768000\t456\t{long_id}\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n"
        ),
        "v1\t/tmp/s\t123\t1797768000\t456\tid\t0199C0DE-1111-4890-ABCD-EF0123456789\t1.0\n"
            .to_owned(),
        "v1\t/tmp/s\t123\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\tv/1\n"
            .to_owned(),
        format!(
            "v1\t/tmp/s\t123\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t{long_ver}\n"
        ),
        "v1\t/tmp/s\t123\t1797768000\t456\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\textra\n"
            .to_owned(),
    ];
    for raw in raw_malformed {
        assert_eq!(owner::parse(raw.as_bytes()), None, "hostile: {raw:?}");
    }
}

/// Plan item U1: `owner::read` validates regular files, rejects oversize files, symlinks, and directories.
#[test]
fn u1_owner_read_handles_absent_valid_oversize_symlink_and_dir() {
    let scratch = ScratchDir::new("u1read");
    let state = scratch.root.join("teams");
    fs::create_dir_all(&state).expect("create state");
    assert_eq!(owner::read(&state), owner::Record::Absent);

    let valid = sample_owner();
    let rendered = owner::render(&valid).expect("valid owner renders");
    let owner_path = state.join("owner");
    fs::write(&owner_path, &rendered).expect("write valid owner");
    fs::set_permissions(&owner_path, fs::Permissions::from_mode(0o600)).expect("chmod owner");
    assert_eq!(owner::read(&state), owner::Record::Parsed(valid));

    let oversized = format!(
        "v1\t/{}\t1\t1\t1\tid\t0199c0de-1111-4890-abcd-ef0123456789\t1.0\n",
        "x".repeat(owner::CAP)
    );
    assert!(oversized.len() > owner::CAP);
    fs::write(&owner_path, &oversized).expect("write oversized owner");
    assert_eq!(owner::read(&state), owner::Record::Damaged);

    let target = scratch.root.join("real-owner");
    fs::write(&target, &rendered).expect("write target");
    fs::remove_file(&owner_path).expect("remove owner");
    std::os::unix::fs::symlink(&target, &owner_path).expect("plant symlink");
    assert_eq!(owner::read(&state), owner::Record::Damaged);

    fs::remove_file(&owner_path).expect("remove symlink");
    fs::create_dir(&owner_path).expect("plant dir");
    assert_eq!(owner::read(&state), owner::Record::Damaged);
}

/// Plan item U2: intent read and rewrite follow T2 grammar, preserve blocks and unrelated bytes, and reject errors.
#[test]
fn u2_intent_read_and_rewrite_t2_grammar_and_blocks() {
    let scratch = ScratchDir::new("u2");
    assert_eq!(
        intent::read(&scratch.root.join("missing")),
        Ok(intent::Intent::NoConfig)
    );
    let dir_cfg = scratch.root.join("dir-cfg");
    fs::create_dir(&dir_cfg).expect("create dir");
    assert_eq!(intent::read(&dir_cfg), Err(intent::IntentError::Unreadable));

    let spaced_outer = "  [teams]  \nenabled = true\n";
    assert_eq!(
        intent::read_text(spaced_outer),
        Ok(intent::Intent::Section { enabled: true })
    );
    assert_eq!(
        intent::rewritten(spaced_outer, false),
        Ok(Some("  [teams]  \nenabled = false\n".to_owned()))
    );

    let spaced_inner = "[ teams ]\nenabled = true\n";
    assert_eq!(
        intent::read_text(spaced_inner),
        Ok(intent::Intent::NoSection)
    );
    assert_eq!(intent::rewritten(spaced_inner, false), Ok(None));

    let block_only = "[prompt]\ninstructions = \"\"\"\n[teams]\nenabled = true\n\"\"\"\n";
    assert_eq!(intent::read_text(block_only), Ok(intent::Intent::NoSection));
    assert_eq!(intent::rewritten(block_only, false), Ok(None));

    let block_and_real = "[prompt]\ninstructions = \"\"\"\n[teams]\nenabled = true\n\"\"\"\n\n[teams]\npoll_secs = 60\nenabled = true\n# keep";
    let expected = "[prompt]\ninstructions = \"\"\"\n[teams]\nenabled = true\n\"\"\"\n\n[teams]\npoll_secs = 60\nenabled = false\n# keep";
    assert_eq!(
        intent::read_text(block_and_real),
        Ok(intent::Intent::Section { enabled: true })
    );
    assert_eq!(
        intent::rewritten(block_and_real, false),
        Ok(Some(expected.to_owned()))
    );

    let inserted = intent::rewritten("[teams]\npoll_secs = 60\n[other]\nx = 1", true)
        .expect("insert enabled")
        .expect("section exists");
    assert_eq!(
        inserted,
        "[teams]\nenabled = true\npoll_secs = 60\n[other]\nx = 1"
    );
    assert_eq!(
        intent::read_text(&inserted),
        Ok(intent::Intent::Section { enabled: true })
    );
}

/// Plan item U2: duplicate `enabled`, duplicate `[teams]`, and unterminated block errors are refused.
#[test]
fn u2_intent_rejects_duplicate_key_duplicate_section_and_bad_block() {
    assert_eq!(
        intent::read_text("[teams]\nenabled = true\nenabled = false\n"),
        Err(intent::IntentError::DuplicateKey)
    );
    assert_eq!(
        intent::read_text("[teams]\nenabled = true\n[teams]\n"),
        Err(intent::IntentError::DuplicateSection)
    );
    assert_eq!(
        intent::read_text("[prompt]\ninstructions = \"\"\"\n[teams]\n"),
        Err(intent::IntentError::Block)
    );
    assert_eq!(
        intent::rewritten("[teams]\nenabled = true\nenabled = false\n", false),
        Err(intent::IntentError::DuplicateKey)
    );
}

/// Plan item U6: Telegram and Teams intent writes serialize on `config_write_lock` and Telegram output is unchanged.
#[test]
fn u6_shared_config_write_lock_serializes_teams_and_telegram_writers() {
    let scratch = ScratchDir::new("u6");
    let cfg = scratch.root.join("config");
    let initial = "[telegram]\nchat_id = 7\n\n[teams]\nenabled = true\n";
    fs::write(&cfg, initial).expect("write config");

    let held = config_write_lock(&cfg, Duration::ZERO).expect("take config write lock");
    assert_eq!(
        intent::persist(&cfg, false, Duration::ZERO),
        Err(intent::IntentError::Busy)
    );
    assert!(
        crate::telegram_lifecycle::persist_intent(&cfg, true).is_err(),
        "Telegram persist_intent must refuse after its wait while config_write_lock is held"
    );
    assert_eq!(read_text(&cfg), initial, "config untouched while lock held");

    drop(held);
    assert!(
        crate::telegram_lifecycle::persist_intent(&cfg, true).is_ok(),
        "Telegram persist_intent succeeds once config_write_lock is released"
    );
    assert_eq!(
        intent::persist(&cfg, false, Duration::from_secs(1)),
        Ok(intent::Intent::Section { enabled: false })
    );
    let final_text = read_text(&cfg);
    assert!(crate::telegram_lifecycle::enabled_in(&final_text));
    assert_eq!(
        intent::read_text(&final_text),
        Ok(intent::Intent::Section { enabled: false })
    );

    assert_eq!(
        crate::telegram_lifecycle::rewritten(None, true),
        "[telegram]\nenabled = true\n"
    );
    assert_eq!(
        crate::telegram_lifecycle::rewritten(Some(initial), true),
        "[telegram]\nchat_id = 7\n\nenabled = true\n[teams]\nenabled = true\n"
    );
}
