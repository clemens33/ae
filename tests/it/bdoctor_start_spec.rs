//! Acceptance of the refusals of a start that a damaged `meta` causes (slice `bdoctor`, part 5 of
//! its contract). A start cannot repair the line. So it stops before it changes anything, and it
//! names `ae doctor`, which names the line.
//!
//! The expected texts come from the contract, never from a run. The refusal for the server rows has
//! its exact pin in `launchx_ambiguous_saved_server_refuses_without_migration_or_seed`.
#![allow(
    clippy::expect_used,
    reason = "a setup that fails names the missing fact"
)]

use std::time::Instant;

use super::{Rig, skip, stop};
use crate::support::{PANE_WAIT, edit_once, seat_recorded};

/// The row of an id with one wrong character.
const DAMAGED: &str = "session_id=d131f25g-49d2-4951-8f4b-835258e62ba7\n";

/// Start an idle session, and wait until its seat has written its rows. The start ends before that.
fn started(rig: &Rig, session: &str) {
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "SETUP: {out}\n{err}");
    let folder = rig.dir(session);
    seat_recorded(
        |file| std::fs::read_to_string(folder.join(file)),
        Instant::now() + PANE_WAIT,
    );
}

/// The value of the only row of the session id.
fn id_of(meta: &str) -> &str {
    let mut ids = meta
        .lines()
        .filter_map(|line| line.strip_prefix("session_id="));
    let id = ids.next().unwrap_or_default();
    assert_eq!(ids.next(), None, "one row of the id: {meta}");
    id
}

/// Put `meta` in place in one step: a tool that still starts reads the old file or the new one.
fn save(rig: &Rig, session: &str, meta: &[u8]) {
    let folder = rig.dir(session);
    std::fs::write(folder.join("meta.next"), meta).expect("the next meta");
    std::fs::rename(folder.join("meta.next"), folder.join("meta")).expect("the meta in place");
}

/// Red: ae writes the next meta, builds the session and runs its tools. Only then
/// `journal_launch_start` in `src/l4_orchestration/session_launch.rs` finds no valid id, and the
/// start takes the session back.
///
/// Kills: a check of a session without workers alone, a check that leaves out the session
/// `orchestrator`, whose saved seats a start judges later than all others, a check that passes over
/// two rows of the id, and a check after the first write. A person may add the right id below the
/// damaged one. The next meta keeps only the first row, so that repair would be lost.
#[test]
fn a_start_refuses_a_damaged_session_id_before_it_changes_anything() {
    if skip() {
        return;
    }
    let rig = Rig::idle("bdoctor-id");
    let sessions = [
        ("lnidsolo", ""),
        ("lnidpair", "seat.worker.0=colead\nprofile.worker.0=idle\n"),
        (
            "lnidtwice",
            "session_id=d131f253-49d2-4951-8f4b-835258e62ba7\n",
        ),
        ("orchestrator", ""),
    ];
    let starts = sessions.map(|(session, more)| {
        started(&rig, session);
        stop(&rig, session);
        let healthy = rig.meta(session);
        let row = format!("session_id={}\n", id_of(&healthy));
        let damaged = edit_once(&healthy, &row, DAMAGED) + more;
        save(&rig, session, damaged.as_bytes());

        let (code, _, err) = rig.launch(&["--local", session]);
        let running = rig.sessions().contains(&session.to_owned());
        (code, err, rig.meta(session) == damaged, running)
    });
    let refused = sessions.map(|(session, _)| {
        let refusal = format!(
            "Error: session '{session}' has doubtful roster metadata (session_id is not a UUID); run 'ae doctor' before resuming.\n"
        );
        (Some(1), refusal, true, false)
    });
    assert_eq!(
        starts, refused,
        "exit code, stderr, same meta, session runs"
    );
}

/// Red: the check before a start leaves out a carriage return at the end of the id. The next `meta`
/// gets the raw value, and the start takes the session back after its tools ran.
///
/// Kills: a check for a UUID alone, words that differ from those of doctor, and a check that comes
/// after the config: in a file with such line endings the path of the config ends so too, and a
/// start says only that it cannot read the config.
#[test]
fn a_start_refuses_an_id_that_ends_with_a_carriage_return() {
    if skip() {
        return;
    }
    let rig = Rig::idle("bdoctor-cr");
    let sessions = ["lncruuid", "lncrempty", "lncrfile"];
    let starts = sessions.map(|session| {
        started(&rig, session);
        stop(&rig, session);
        let healthy = rig.meta(session);
        let row = format!("session_id={}\n", id_of(&healthy));
        let damaged = match session {
            "lncruuid" => edit_once(&healthy, &row, &row.replace('\n', "\r\n")),
            "lncrempty" => edit_once(&healthy, &row, "session_id=\r\n"),
            _ => healthy.replace('\n', "\r\n"),
        };
        save(&rig, session, damaged.as_bytes());

        let (code, _, err) = rig.launch(&["--local", session]);
        let running = rig.sessions().contains(&session.to_owned());
        (code, err, rig.meta(session) == damaged, running)
    });
    let refused = sessions.map(|session| {
        let refusal = format!(
            "Error: session '{session}' has doubtful roster metadata (session_id ends with a carriage return); run 'ae doctor' before resuming.\n"
        );
        (Some(1), refusal, true, false)
    });
    assert_eq!(
        starts, refused,
        "exit code, stderr, same meta, session runs"
    );
}

/// Control, green on the base. The session runs, so a person can still look at it. A carriage return
/// at the end of another line stops no start, and the id stays.
#[test]
fn a_carriage_return_stops_no_running_session_and_no_other_line() {
    if skip() {
        return;
    }
    let rig = Rig::idle("bdoctor-cr-ok");
    let session = "lncrok";
    started(&rig, session);
    let healthy = rig.meta(session);
    let id = id_of(&healthy);
    let row = format!("session_id={id}\n");
    let damaged = edit_once(&healthy, &row, &format!("session_id={id}\r\n"));
    save(&rig, session, damaged.as_bytes());
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(out.contains("is running. Attach with: "), "{out}");

    stop(&rig, session);
    let other = edit_once(&healthy, "layout=vertical\n", "layout=vertical\r\n");
    save(&rig, session, other.as_bytes());
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(id_of(&rig.meta(session)), id);
}

/// Control, green on the base. An empty or a missing id is no damage: the session gets a new one. A
/// damaged id of a running session does not stop a person who wants to see that session. An id in
/// capitals is an id, for doctor too: a refusal would send a person to a report without a line.
#[test]
fn a_missing_id_and_a_running_session_are_no_reason_to_refuse() {
    if skip() {
        return;
    }
    let rig = Rig::idle("bdoctor-no-id");
    for (session, no_id) in [("lnidempty", "session_id=\n"), ("lnidmissing", "")] {
        started(&rig, session);
        let healthy = rig.meta(session);
        let first = id_of(&healthy);
        let row = format!("session_id={first}\n");
        save(&rig, session, edit_once(&healthy, &row, DAMAGED).as_bytes());
        let (code, out, err) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(0), "{session}: {out}\n{err}");
        assert!(
            out.contains("is running. Attach with: "),
            "{session}: {out}"
        );

        stop(&rig, session);
        save(&rig, session, edit_once(&healthy, &row, no_id).as_bytes());
        let (code, out, err) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(0), "{session}: {out}\n{err}");
        let next = rig.meta(session);
        let id = id_of(&next);
        assert!(id.len() == 36 && id != first, "{session}: a new id: {id:?}");
    }

    // `uuidgen` of macOS prints capitals, and a person may repair the line with it.
    let session = "lnidcapitals";
    started(&rig, session);
    stop(&rig, session);
    let healthy = rig.meta(session);
    let id = id_of(&healthy);
    let row = format!("session_id={id}\n");
    let capitals = format!("session_id={}\n", id.to_uppercase());
    save(
        &rig,
        session,
        edit_once(&healthy, &row, &capitals).as_bytes(),
    );
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "{session}: {out}\n{err}");
    let next = rig.meta(session);
    assert!(id_of(&next).eq_ignore_ascii_case(id), "{session}: {next}");
}

/// Red: `src/l4_orchestration/migrate.rs:415` says only that the meta could not be read.
#[test]
fn a_start_that_cannot_read_the_meta_as_text_names_doctor() {
    if skip() {
        return;
    }
    let rig = Rig::idle("bdoctor-bytes");
    let session = "lnbytes";
    started(&rig, session);
    stop(&rig, session);
    let mut damaged = edit_once(&rig.meta(session), "layout=vertical\n", "").into_bytes();
    damaged.extend(b"layout=vert\xffical\n");
    save(&rig, session, &damaged);

    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(1), "{out}\n{err}");
    let last = err.lines().last().unwrap_or_default();
    assert!(
        last.starts_with("Error: ") && last.contains(session) && last.ends_with("run 'ae doctor'."),
        "{err}"
    );
    let kept = std::fs::read(rig.dir(session).join("meta")).expect("the meta");
    assert!(kept == damaged, "a refusal changes nothing");
    assert!(!rig.sessions().contains(&session.to_owned()), "{session}");
}
