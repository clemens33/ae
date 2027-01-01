use super::{Seat, folder, read};
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn hookstate165_a_regular_record_belongs_to_one_seat() -> std::io::Result<()> {
    let dir = std::env::temp_dir().join(format!("ae-hookstate-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let launch = "33333333-dddd-4444-8ddd-dddddddddddd";
    let recorded = "87654321-aaaa-4111-8aaa-aaaaaaaaaaaa";
    let slot = "spawned.3";
    let seat = |slot, launch, pid, recorded| Seat {
        slot,
        launch,
        pid,
        recorded,
        store: None,
    };
    let own = seat(slot, launch, 321, recorded);
    let path = dir.join("hookstate").join(format!("{slot}.{launch}"));
    assert_eq!(folder(&dir, slot, launch), Some(path.clone()));
    assert!(folder(&dir, "../main", launch).is_none());
    assert!(folder(&dir, slot, "../other").is_none());
    fs::create_dir_all(&path)?;
    let file = path.join("state");
    let row = format!(
        r#"{{"v":1,"n":9,"pid":321,"session":"{recorded}","prompt":"","phase":"ended","class":"","at":55}}"#
    );
    fs::write(&file, &row)?;
    assert!(read(&dir, &own).is_some());
    for other in [
        seat("main", launch, 321, recorded),
        seat(slot, recorded, 321, recorded),
        seat(slot, launch, 123, recorded),
        seat(slot, launch, 321, launch),
    ] {
        assert!(read(&dir, &other).is_none());
    }
    let mut cleared = seat(slot, launch, 321, launch);
    cleared.store = Some(&dir);
    assert!(read(&dir, &cleared).is_none());
    fs::create_dir(dir.join("sessions"))?;
    let proof = format!(r#"{{"sessionId":"{recorded}"}}"#);
    fs::write(dir.join("sessions/321.json"), proof)?;
    assert!(read(&dir, &cleared).is_some());
    fs::write(&file, format!("{row:513}"))?;
    assert!(read(&dir, &own).is_none());
    fs::write(&file, row)?;
    let saved = dir.join("saved");
    fs::rename(&path, &saved)?;
    symlink(&saved, &path)?;
    assert!(read(&dir, &own).is_none());
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    symlink(saved.join("state"), file)?;
    assert!(read(&dir, &own).is_none());
    fs::remove_dir_all(dir)
}

#[test]
fn permage195_a_bypass_check_calls_from_three_minutes_on() {
    assert!(!super::bypass_due(179_999));
    assert!(super::bypass_due(180_000));
}
