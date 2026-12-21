//! T5b P1: recorded source, refusal order, and revive admission.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::telegram::bridge::Paths;

use super::super::{
    Autostart, autostart_on, config_write_lock, intent, restart_on, run, source, start_with,
};
use super::{ScratchDir, plant_settings_files, read_text};

fn server(scratch: &ScratchDir) -> ServerId {
    ServerId::Selected(Selector::Socket(scratch.root.join("s")))
}

fn source_of(paths: &Paths) -> source::Source {
    source::Source {
        config: paths.config.clone(),
        home: paths.home.clone(),
    }
}

fn record(paths: &Paths) -> PathBuf {
    let state = paths.ae_home.join("teams");
    fs::create_dir_all(&state).expect("state dir");
    fs::write(
        state.join("source"),
        format!("v1\t{}\t{}\n", paths.config.display(), paths.home.display()),
    )
    .expect("plant recorded source");
    state
}

fn start(paths: &Paths, server: &ServerId) -> (u8, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = start_with(
        paths,
        server,
        Path::new("/bin/false"),
        Duration::ZERO,
        &mut out,
        &mut err,
    )
    .expect("start writes to memory");
    (code, String::from_utf8(err).expect("UTF-8 error"))
}

#[test]
fn recorded_source_strict_roundtrip_and_refuses_hostile_shapes() {
    let exact = "v1\t/with space/ä/config\t/ユーザー/home\n";
    let expected = source::Source {
        config: "/with space/ä/config".into(),
        home: "/ユーザー/home".into(),
    };
    assert_eq!(source::parse(exact.as_bytes()), Some(expected.clone()));
    assert_eq!(source::render(&expected).as_deref(), Some(exact));

    for damaged in [
        "v2\t/a\t/b\n",
        "v1\ta\t/b\n",
        "v1\t/a\tb\n",
        "v1\t/a\t/b",
        "v1\t/a\t/b\r\n",
        "v1\t/a\t/b\n\n",
        "v1\t/a\t/b\textra\n",
        "v1\t/a\t/\n/b\n",
        "v1\t/a\t/b\u{7f}\n",
        "v1\t/a\u{0}\t/b\n",
    ] {
        assert_eq!(source::parse(damaged.as_bytes()), None, "{damaged:?}");
    }
    assert_eq!(source::parse(b"v1\t/\xff\t/b\n"), None);
    let at_cap = format!("/{}", "x".repeat(1023));
    let good = source::Source {
        config: at_cap.into(),
        home: "/h".into(),
    };
    assert!(source::render(&good).is_some());
    let too_long = source::Source {
        config: format!("/{}", "x".repeat(1024)).into(),
        ..good
    };
    assert!(source::render(&too_long).is_none());
    assert!(source::parse(format!("v1\t{}\t/h\n", too_long.config.display()).as_bytes()).is_none());
}

#[test]
fn source_read_distinguishes_absent_damage_and_a_real_record() {
    let scratch = ScratchDir::new("source-read");
    let state = scratch.root.join("teams");
    assert_eq!(source::read(&state), source::SourceRead::Absent);
    assert!(!state.exists());
    fs::create_dir(&state).expect("state dir");
    let external = scratch.root.join("outside");
    let valid = b"v1\t/config\t/home\n";
    fs::write(&external, valid).expect("outside file");
    let file = state.join("source");
    symlink(&external, &file).expect("plant link");
    assert_eq!(source::read(&state), source::SourceRead::Damaged);
    fs::remove_file(&file).expect("remove link");
    fs::create_dir(&file).expect("plant directory");
    assert_eq!(source::read(&state), source::SourceRead::Damaged);
    fs::remove_dir(&file).expect("remove directory");
    fs::write(&file, vec![b'x'; 4097]).expect("plant oversize");
    assert_eq!(source::read(&state), source::SourceRead::Damaged);
    fs::write(&file, valid).expect("plant valid record");
    let expected = source::Source {
        config: "/config".into(),
        home: "/home".into(),
    };
    assert_eq!(
        source::read(&state),
        source::SourceRead::Recorded(expected.clone())
    );
    let too_long = source::Source {
        config: format!("/{}", "x".repeat(1024)).into(),
        ..expected
    };
    assert!(source::write(&state, &too_long).is_err());
    assert_eq!(fs::read(&file).expect("source unchanged"), valid);
    assert_eq!(fs::read(&external).expect("outside unchanged"), valid);
}

#[test]
fn source_writer_roundtrips_unicode_and_spaces_and_rejects_oversize_before_writing() {
    let scratch = ScratchDir::new("source-write");
    let state = scratch.root.join("teams");
    fs::create_dir(&state).expect("state");
    let expected = source::Source {
        config: scratch.root.join("config space ä"),
        home: scratch.root.join("home Raum"),
    };
    let oversized = source::Source {
        config: format!("/{}", "x".repeat(1024)).into(),
        home: expected.home.clone(),
    };
    assert!(source::write(&state, &oversized).is_err());
    assert_eq!(fs::read_dir(&state).expect("empty state").count(), 0);
    source::write(&state, &expected).expect("write valid source");
    let exact = format!(
        "v1\t{}\t{}\n",
        expected.config.display(),
        expected.home.display()
    );
    assert_eq!(read_text(&state.join("source")), exact);
    assert_eq!(source::read(&state), source::SourceRead::Recorded(expected));
    assert!(source::write(&state, &oversized).is_err());
    assert_eq!(read_text(&state.join("source")), exact);
    assert_eq!(fs::read_dir(&state).expect("one source").count(), 1);
}

#[test]
fn absent_source_never_first_activates_or_creates_state() {
    let scratch = ScratchDir::new("no-source");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let selected = server(&scratch);
    let state = paths.ae_home.join("teams");
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, Path::new("/bin/false"), false),
        Autostart::NoSource
    );
    assert!(!state.exists());
    let _ = restart_on(&paths.ae_home, Path::new("/bin/false"));
    assert!(!state.exists());
    assert!(!scratch.root.join("s").exists());
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: true })
    );
}

#[test]
fn start_without_a_source_and_with_held_owner_never_records_paths() {
    let scratch = ScratchDir::new("source-held");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
    let state = paths.ae_home.join("teams");
    fs::create_dir(&state).expect("state dir");
    let _held = crate::store::lock(&state.join("owner.lock"), Duration::ZERO).expect("hold owner");
    let (code, err) = start(&paths, &server(&scratch));
    assert_ne!(code, 0);
    assert!(err.contains("run ae teams stop first"), "{err}");
    assert!(!state.join("source").exists());
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: false })
    );
    assert!(!scratch.root.join("s").exists());
}

#[test]
fn revive_checks_off_suppressed_busy_held_and_unprobed_without_spawning() {
    let scratch = ScratchDir::new("source-admission");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
    let state = record(&paths);
    let selected = server(&scratch);
    let core = Path::new("/bin/false");
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, core, false),
        Autostart::Off
    );
    assert!(!state.join("owner.lock").exists());
    assert!(!state.join("control.lock").exists());

    fs::write(
        &paths.config,
        read_text(&paths.config).replace("enabled = false", "enabled = true"),
    )
    .expect("enable");
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, core, true),
        Autostart::Suppressed
    );
    assert!(!state.join("control.lock").exists());

    let control =
        crate::store::lock(&state.join("control.lock"), Duration::ZERO).expect("hold control");
    let began = Instant::now();
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, core, false),
        Autostart::Busy
    );
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "revive waited on the busy control lock: {:?}",
        began.elapsed()
    );
    drop(control);
    let held = crate::store::lock(&state.join("owner.lock"), Duration::ZERO).expect("hold owner");
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, core, false),
        Autostart::Held
    );
    drop(held);
    fs::remove_file(state.join("owner.lock")).expect("remove released fixture lock");
    fs::create_dir(state.join("owner.lock")).expect("damage owner lock");
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, core, false),
        Autostart::Unprobed
    );
    assert!(!scratch.root.join("s").exists());
    assert_eq!(
        source::read(&state),
        source::SourceRead::Recorded(source_of(&paths))
    );
    assert!(!state.join("halt").exists());
}

#[test]
fn damaged_source_refuses_start_stop_and_automatic_entries() {
    let scratch = ScratchDir::new("source-damaged");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let state = record(&paths);
    fs::write(state.join("source"), b"bad source\n").expect("damage source");
    let selected = server(&scratch);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let start_tail = vec![
        "start".to_owned(),
        "--config".to_owned(),
        paths.config.display().to_string(),
    ];
    assert_ne!(
        run(&paths.ae_home, &start_tail, &mut out, &mut err).expect("start"),
        0
    );
    assert!(String::from_utf8_lossy(&err).contains("bridge source is unreadable"));
    err.clear();
    let tail = vec![
        "stop".to_owned(),
        "--config".to_owned(),
        paths.config.display().to_string(),
    ];
    assert_ne!(
        run(&paths.ae_home, &tail, &mut out, &mut err).expect("stop"),
        0
    );
    assert!(String::from_utf8_lossy(&err).contains("bridge source is unreadable"));
    assert_eq!(
        autostart_on(&paths.ae_home, &selected, Path::new("/bin/false"), false),
        Autostart::SourceDamaged
    );
    let _ = restart_on(&paths.ae_home, Path::new("/bin/false"));
    assert_eq!(read_text(&state.join("source")), "bad source\n");
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: true })
    );
    assert!(!scratch.root.join("s").exists());
    assert!(!state.join("owner.lock").exists());
}

#[test]
fn failed_open_records_source_but_does_not_enable_or_spawn() {
    let scratch = ScratchDir::new("source-open");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
    let state = paths.ae_home.join("teams");
    fs::create_dir(&state).expect("state dir");
    fs::write(state.join("binding"), "not a binding\n").expect("damage binding");
    let (code, err) = start(&paths, &server(&scratch));
    assert_ne!(code, 0);
    assert!(err.contains("source was recorded"), "{err}");
    assert!(err.contains("nothing was enabled or started"), "{err}");
    assert_eq!(
        source::read(&state),
        source::SourceRead::Recorded(source_of(&paths))
    );
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: false })
    );
    assert!(!scratch.root.join("s").exists());
}

#[test]
fn failed_intent_write_reports_recorded_source_and_does_not_spawn() {
    let scratch = ScratchDir::new("source-write-intent");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
    let _held = config_write_lock(&paths.config, Duration::ZERO).expect("hold shared writer lock");
    let (code, err) = start(&paths, &server(&scratch));
    assert_ne!(code, 0);
    assert!(err.contains("source was recorded"), "{err}");
    assert!(err.contains("intent was not written"), "{err}");
    assert!(err.contains("nothing started"), "{err}");
    assert_eq!(
        source::read(&paths.ae_home.join("teams")),
        source::SourceRead::Recorded(source_of(&paths))
    );
    assert_eq!(
        intent::read(&paths.config),
        Ok(intent::Intent::Section { enabled: false })
    );
    assert!(!scratch.root.join("s").exists());
}

#[test]
fn invalid_first_start_creates_nothing_and_revive_dedupe_is_durable() {
    let scratch = ScratchDir::new("source-dedupe");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let valid = read_text(&paths.config);
    let broken = valid.replace("account_id =", "wrong_account_setting =");
    fs::write(&paths.config, broken).expect("break settings");
    assert_ne!(start(&paths, &server(&scratch)).0, 0);
    assert!(!paths.ae_home.join("teams").exists());

    // A previous valid activation recorded these paths before settings broke.
    let state = record(&paths);
    for _ in 0..3 {
        assert_eq!(
            autostart_on(
                &paths.ae_home,
                &server(&scratch),
                Path::new("/bin/false"),
                false
            ),
            Autostart::Refused(source::Told::Settings)
        );
    }
    let told = fs::read(state.join("revive-told")).expect("durable dedupe");
    assert_eq!(
        source::parse_told(&told),
        Some(vec![source::Told::Settings])
    );
    assert_eq!(
        source::render_told(&[source::Told::Settings]).as_bytes(),
        told
    );
    assert!(source::parse_told(b"unknown-refusal\n").is_none());
    assert!(source::parse_told(&[told.as_slice(), told.as_slice()].concat()).is_none());
    assert!(!scratch.root.join("s").exists());
}

#[test]
fn teams_cursor_lock_is_registration_and_holds_archive_snapshot() {
    let scratch = ScratchDir::new("cursor-registration");
    let file = "teams-outbound.cursor.lock";
    assert!(crate::store::registration_file(file));
    assert!(!crate::store::registration_file("arbitrary-user.lock"));
    let held =
        crate::store::lock(&scratch.root.join(file), Duration::ZERO).expect("hold Teams cursor");
    assert!(crate::archive::publish::hold_retained_sources(&scratch.root).is_err());
    drop(held);
    assert!(crate::archive::publish::hold_retained_sources(&scratch.root).is_ok());
}

#[test]
fn proven_running_revives_leave_worker_state_bytes_unchanged() {
    let scratch = ScratchDir::new("source-running");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let state = record(&paths);
    let selected = server(&scratch);
    let _guard = super::lifecycle_spec::TmuxGuard(selected.clone());
    super::lifecycle_spec::start_sleep_session(&selected, &scratch.root, "ae-teams");
    let _owner = super::lifecycle_spec::plant_proven_running_owner(&state, &selected);
    let files = ["halt", "scan", "binding", "targets/store-fixture"];
    fs::create_dir_all(state.join("targets")).expect("store");
    for name in files {
        fs::write(state.join(name), name).expect("opaque worker state");
    }
    for _ in 0..10 {
        assert_eq!(
            autostart_on(&paths.ae_home, &selected, Path::new("/bin/false"), false),
            Autostart::Held
        );
    }
    for name in files {
        assert_eq!(read_text(&state.join(name)), name);
    }
    assert_eq!(
        source::read(&state),
        source::SourceRead::Recorded(source_of(&paths))
    );
}

#[test]
fn doctor_reports_recorded_source_and_durable_reach_without_creating_state() {
    let scratch = ScratchDir::new("source-doctor");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let row = super::super::doctor_row(&paths.ae_home);
    assert!(row.starts_with("teams: "));
    assert!(!paths.ae_home.join("teams").exists());
    let _ = record(&paths);
    let row = super::super::doctor_row(&paths.ae_home);
    assert!(row.contains("stopped"), "{row}");
    assert!(row.contains(&paths.config.display().to_string()), "{row}");
    assert!(row.contains("reach: unknown"), "{row}");
}

fn state_files(state: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(state)
        .expect("state files")
        .map(|entry| {
            let entry = entry.expect("directory entry");
            (
                entry.file_name(),
                fs::read(entry.path()).expect("state file"),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn upgrade_of_stopped_and_default_off_state_adds_no_teams_file() {
    let scratch = ScratchDir::new("source-upgrade-off");
    let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let state = paths.ae_home.join("teams");
    fs::write(&paths.config, "[workspace]\nmain = lead\n").expect("default-off config");
    let _ = crate::migrate::onto(&paths.ae_home, Path::new("/bin/false"), "2026.12.21")
        .expect("default-off upgrade");
    assert!(!state.exists());

    // A prior activation has these lock files and a recorded source. With
    // no section the upgrade must not take ownership or create new state.
    let state = record(&paths);
    fs::write(state.join("control.lock"), []).expect("prior control lock");
    fs::write(state.join("owner.lock"), []).expect("prior owner lock");
    let before = state_files(&state);
    let _ = crate::migrate::onto(&paths.ae_home, Path::new("/bin/false"), "2026.12.21")
        .expect("recorded default-off upgrade");
    assert_eq!(state_files(&state), before);

    // The enabled intent with a stopped daemon is also a no-op on upgrade.
    let _ = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
    let config_before = fs::read(&paths.config).expect("config");
    let _ = crate::migrate::onto(&paths.ae_home, Path::new("/bin/false"), "2026.12.21")
        .expect("stopped upgrade");
    assert_eq!(state_files(&state), before);
    assert_eq!(fs::read(&paths.config).expect("config"), config_before);
    assert!(!scratch.root.join("s").exists());
}

#[test]
fn upgrade_never_kills_a_disabled_or_legacy_unrecorded_owner() {
    for (tag, recorded, enabled) in [
        ("upgrade-disabled", true, false),
        ("upgrade-legacy", false, true),
    ] {
        let scratch = ScratchDir::new(tag);
        let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", enabled);
        let state = paths.ae_home.join("teams");
        if recorded {
            let _ = record(&paths);
        }
        let selected = server(&scratch);
        let _guard = super::lifecycle_spec::TmuxGuard(selected.clone());
        super::lifecycle_spec::start_sleep_session(&selected, &scratch.root, "ae-teams");
        let _owner = super::lifecycle_spec::plant_proven_running_owner(&state, &selected);
        let owner_before = super::lifecycle_spec::live_owner_for(&selected);
        let before = state_files(&state);
        let config_before = fs::read(&paths.config).expect("config");
        let notes = crate::migrate::onto(&paths.ae_home, Path::new("/bin/false"), "2026.12.21")
            .expect("refused upgrade");
        assert_eq!(state_files(&state), before);
        assert_eq!(fs::read(&paths.config).expect("config"), config_before);
        assert_eq!(
            super::lifecycle_spec::live_owner_for(&selected),
            owner_before
        );
        if !recorded {
            assert!(
                notes
                    .iter()
                    .any(|note| note.contains("run ae teams stop, then ae teams start")),
                "{notes:?}"
            );
        }
    }
}
