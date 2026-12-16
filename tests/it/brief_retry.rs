//! The undelivered-brief retry, black-box: the WIRING, not the grammar.
//!
//! The record's own grammar, its damage classes and the gate that weighs one
//! against a cycle are unit-tested beside the code, where a hostile byte string
//! needs no pane. What cannot be proven there is the part that spans processes:
//! that the session's own watchdog FINDS a record, that it reaches the leg
//! through the one helper it already shells to, that it spends exactly one
//! attempt per cycle, and that the text it delivers comes from the record
//! rather than from whoever triggered it.
//!
//! So the arms here run the real daemon against a real tmux server, with the
//! `send` helper replaced by a script that records what it was asked to do.
//! That script is the assertion surface: a brief ae never tried to deliver
//! leaves no line in it.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixtures build and inspect real directories with expect on the fixture \
              I/O; the capability boundary is about what PRODUCT code may reach"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::phase2::{run_tmux, tmux_present};

/// How long an arm waits for a real daemon cycle before it fails rather than
/// hangs. The daemon runs at `--interval 1`, so this is many cycles.
const BUDGET: Duration = Duration::from_secs(20);

/// The brief every fixture plants, with the newline a real brief carries.
const BRIEF: &str = "⟦ae:brief from lead⟧\nbuild the thing\n\nreply when done";

struct Rig {
    scratch: PathBuf,
    root: PathBuf,
    dir: PathBuf,
    socket: PathBuf,
    config: PathBuf,
    home: PathBuf,
}

impl Rig {
    /// A state root with one session, a live tmux server, and a roster seat
    /// whose pane really exists on it.
    fn new(tag: &str) -> Self {
        let scratch = super::cli::OwnedScratch::root("briefretry", tag).keep();
        let root = scratch.join("state");
        let dir = root.join("sessions").join("fixture");
        let home = scratch.join("home");
        for path in [&dir, &home] {
            assert!(fs::create_dir_all(path).is_ok(), "a fixture dir");
        }
        if !tmux_present(&scratch) {
            let _ = fs::remove_dir_all(&scratch);
            panic!(
                "tmux is not runnable here, so the retry's real-server arms cannot be proven; \
                 install tmux or run this suite where one exists"
            );
        }
        let socket = scratch.join("sock");
        let config = scratch.join("config");
        assert!(
            fs::write(&config, "[profiles]\ncl = \"claude\"\n").is_ok(),
            "a fixture config"
        );
        let rig = Self {
            scratch,
            root,
            dir,
            socket,
            config,
            home,
        };
        rig.tmux(&["new-session", "-d", "-s", "fixture", "sleep", "300"]);
        rig
    }

    /// One tmux call on this rig's OWN private socket, never a real server.
    fn tmux(&self, args: &[&str]) -> String {
        let mut all = vec!["-S".to_owned(), self.socket.display().to_string()];
        all.extend(args.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&all, &self.scratch).1
    }

    /// The pane id tmux really gave the seat's window.
    fn pane(&self) -> String {
        self.tmux(&["list-panes", "-t", "=fixture", "-F", "#{pane_id}"])
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// Publish a meta naming this server and one spawned seat at `pane`.
    fn seat(&self, pane: &str, launch_id: &str) {
        self.seats(pane, &[("spawned.1", "scribe")], launch_id);
    }

    /// The same, for as many spawned seats as an arm needs.
    fn seats(&self, pane: &str, roster: &[(&str, &str)], launch_id: &str) {
        use std::fmt::Write as _;
        let mut meta = format!(
            "mode=local\nmeta_version=2\nsession=fixture\ntmux_server_kind=socket\ntmux_server={}\n\
             seat.main=lead\nprofile.main=cl\nagent_bin.main=claude\nlaunch_id.main=tok-main\n",
            self.socket.display()
        );
        for (slot, name) in roster {
            let _ = write!(
                meta,
                "seat.{slot}={name}\nprofile.{slot}=cl\nagent_bin.{slot}=claude\n\
                 launch_id.{slot}={launch_id}\npane.{slot}={pane}\n"
            );
        }
        assert!(fs::write(self.dir.join("meta"), meta).is_ok(), "a meta");
    }

    /// The `send` helper the daemon shells to, replaced by a script that
    /// records every delivery it was asked to make and succeeds.
    fn recording_send(&self) {
        use std::os::unix::fs::PermissionsExt as _;
        let send = self.dir.join("send");
        assert!(
            fs::write(
                &send,
                "#!/bin/sh\nprintf '%s|%s|%s\\n' \"${_AE_EVENT_ACTION:-none}\" \"$1\" \"$2\" \
                 >> \"$(dirname \"$0\")/delivered\"\nexit 0\n",
            )
            .is_ok(),
            "the send helper"
        );
        assert!(
            fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).is_ok(),
            "an executable send helper"
        );
    }

    /// Plant one record for `slot`, exactly as the grammar spells it.
    fn record(&self, slot: &str, pane: &str, launch_id: &str, attempts: u32, created: i64) {
        let body = format!(
            "brief-retry 1\nslot={slot}\nreference=spawn-{slot}\npane={pane}\n\
             launch_id={launch_id}\nactor=lead\nattempts={attempts}\ncreated={created}\n\
             phase=armed\nbody\n{BRIEF}"
        );
        assert!(
            fs::write(self.dir.join(format!("brief-retry.{slot}.rec")), body).is_ok(),
            "a planted record"
        );
    }

    fn record_path(&self, slot: &str) -> PathBuf {
        self.dir.join(format!("brief-retry.{slot}.rec"))
    }

    /// Everything the recording `send` was asked to deliver, so far.
    fn delivered(&self) -> String {
        fs::read_to_string(self.dir.join("delivered")).unwrap_or_default()
    }

    fn events(&self) -> String {
        fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default()
    }

    /// Run the real daemon until `done` holds, or fail rather than hang.
    fn watch_until(&self, done: impl Fn() -> bool) -> bool {
        let out = fs::File::create(self.scratch.join("daemon-out")).expect("daemon stdout");
        let err = fs::File::create(self.scratch.join("daemon-err")).expect("daemon stderr");
        let mut child = super::cli::ae()
            .arg("_watchdog-run")
            .arg(&self.dir)
            .args([
                "--interval",
                "1",
                "--stale-secs",
                "999999",
                "--tg-supervise-secs",
                "0",
            ])
            .env("HOME", &self.home)
            .env("AE_HOME", &self.root)
            .env("CONFIG_FILE", &self.config)
            .stdout(out)
            .stderr(err)
            .spawn()
            .expect("the ae binary should spawn");
        let deadline = Instant::now() + BUDGET;
        let mut held = false;
        while Instant::now() < deadline {
            if done() {
                held = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        held
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        let _ = fs::remove_dir_all(&self.scratch);
    }
}

fn now() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or_default(),
    )
    .unwrap_or_default()
}

/// THE WIRING. A record the gate would deliver reaches the leg through the one
/// helper the daemon already shells to, named by the retry action and by the
/// SEAT — never by the record's own contents, which the helper reads itself.
#[test]
fn a_deliverable_record_reaches_the_leg_through_the_watchdogs_one_helper() {
    let rig = Rig::new("wiring");
    let pane = rig.pane();
    rig.seat(&pane, "tok-1");
    rig.recording_send();
    rig.record("spawned.1", &pane, "tok-1", 0, now());

    let called = rig.watch_until(|| rig.delivered().contains("brief-retry|"));
    assert!(
        called,
        "the daemon never asked the helper to retry the brief; it delivered: {:?}",
        rig.delivered()
    );
    let line = rig
        .delivered()
        .lines()
        .find(|line| line.starts_with("brief-retry|"))
        .unwrap_or_default()
        .to_owned();
    // The seat is named; the message word carries NOTHING that reaches a pane.
    assert!(
        line.starts_with("brief-retry|scribe|"),
        "the retry names the seat: {line}"
    );
    assert!(
        !line.contains("build the thing"),
        "the brief's text must never ride the argv: {line}"
    );
}

/// A legacy `undelivered.<name>.txt` carries no record, and no glob may ever
/// qualify one into a brief. Planted beside a session with no record at all,
/// it must leave the helper untouched.
#[test]
fn a_recordless_undelivered_file_is_never_delivered() {
    let rig = Rig::new("inert");
    let pane = rig.pane();
    rig.seat(&pane, "tok-1");
    rig.recording_send();
    assert!(
        fs::write(rig.dir.join("undelivered.scribe.txt"), BRIEF).is_ok(),
        "a legacy undelivered file"
    );

    // Give the daemon real cycles to be wrong in.
    let delivered_something = rig.watch_until(|| rig.delivered().contains("brief-retry|"));
    assert!(
        !delivered_something,
        "a recordless file was delivered as a brief: {:?}",
        rig.delivered()
    );
}

/// Permanent damage is set aside ONCE, so the same bytes are never read as a
/// brief again, and the ledger says the record ended.
#[test]
fn a_permanently_damaged_record_is_set_aside_and_named_in_the_ledger() {
    let rig = Rig::new("damaged");
    let pane = rig.pane();
    rig.seat(&pane, "tok-1");
    rig.recording_send();
    assert!(
        fs::write(rig.record_path("spawned.1"), "not a record at all\n").is_ok(),
        "a damaged record"
    );

    let aside = rig.dir.join("brief-retry.spawned.1.rec.damaged");
    // The give-up is appended AFTER the rename, and the daemon dies the moment
    // the wait holds: wait for the ledger too, or a kill between them loses it.
    let ended = rig.watch_until(|| aside.exists() && rig.events().contains("brief-gave-up"));
    let ledger = rig.events();
    assert!(aside.exists(), "the damaged record was never set aside");
    assert!(
        !rig.record_path("spawned.1").exists(),
        "the damaged record is gone from the name a reader would use"
    );
    assert!(ended, "the give-up was never recorded: {ledger}");
    // THE ACTOR IS THE WATCHDOG, not a spawner: the record could not be read,
    // so there is no spawner to name and ae must not invent one.
    assert!(
        ledger.contains("\"actor\":\"watchdog\""),
        "an unreadable record's give-up is the watchdog's own: {ledger}"
    );
    assert!(
        !rig.delivered().contains("brief-retry|"),
        "damaged bytes were delivered as a brief: {:?}",
        rig.delivered()
    );
}

/// THE ROTATION. Oldest-created goes first, but the leg answers `Skip` for a
/// seat that is not ready and a Skip mutates NOTHING — so without a cursor the
/// same oldest record is recomputed and re-picked every cycle, and every newer
/// brief behind it waits out the whole 30-minute bound. One stuck seat in a
/// batch spawn is enough.
///
/// The fixture is that shape exactly: three records, and a `send` that succeeds
/// without consuming any of them, so every cycle faces the same three. A daemon
/// that picks by age alone reaches only the oldest, forever. This arm requires
/// all three to have been reached.
#[test]
fn a_stuck_oldest_record_cannot_starve_the_briefs_behind_it() {
    let rig = Rig::new("rotation");
    let pane = rig.pane();
    rig.seats(
        &pane,
        // The ROSTER order is reversed against the slot order on purpose: a
        // stable sort alone would then put beta first, so this fixture can
        // tell a real tiebreak from an accident of enumeration order.
        &[
            ("spawned.2", "beta"),
            ("spawned.1", "alpha"),
            ("spawned.3", "gamma"),
        ],
        "tok-1",
    );
    rig.recording_send();
    // ALPHA IS THE OLDEST, and is the one a by-age daemon would never leave.
    // Alpha and beta share a created SECOND on purpose: the order has to be
    // TOTAL, because two records that can swap places between cycles are two
    // the rotation could step over forever — the very starvation the cursor
    // exists to stop. The slot breaks that tie, so alpha stays ahead of beta.
    // They are planted in reverse so no filesystem or roster accident decides.
    let base = now();
    rig.record("spawned.3", &pane, "tok-1", 0, base - 100);
    rig.record("spawned.2", &pane, "tok-1", 0, base - 300);
    rig.record("spawned.1", &pane, "tok-1", 0, base - 300);

    let all_three = rig.watch_until(|| {
        let delivered = rig.delivered();
        ["alpha", "beta", "gamma"]
            .iter()
            .all(|name| delivered.contains(&format!("brief-retry|{name}|")))
    });
    assert!(
        all_three,
        "the rotation never reached every record — a stuck oldest starves the rest. \
         delivered: {:?}",
        rig.delivered()
    );
    // AND THE ORDER IS STILL OLDEST-FIRST, with the slot breaking the tie.
    let first = rig
        .delivered()
        .lines()
        .find(|line| line.starts_with("brief-retry|"))
        .unwrap_or_default()
        .to_owned();
    assert!(
        first.starts_with("brief-retry|alpha|"),
        "the oldest brief goes first, and the lower slot breaks a tied second: {first}"
    );
}

/// Damage classification is OUTSIDE the one-per-cycle delivery budget: a
/// damaged record and a deliverable one are both handled in the SAME cycle, so
/// one unreadable file cannot eat the attempt that belonged to a live brief.
#[test]
fn damage_is_classified_outside_the_one_delivery_a_cycle_budget() {
    let rig = Rig::new("budget");
    let pane = rig.pane();
    rig.seats(
        &pane,
        &[("spawned.1", "broken"), ("spawned.2", "waiting")],
        "tok-1",
    );
    rig.recording_send();
    let base = now();
    // PERSISTENT damage, which is what makes this pin bite. Damage that is
    // renamed away after one cycle would prove nothing: the delivery could
    // simply be the NEXT cycle's, and a budget the damage really did consume
    // would still pass. An unreadable file with a FRESH mtime is never
    // destroyed — lead's dating rule — so it is there on every cycle, and the
    // only way a delivery ever happens is if damage costs no attempt.
    let broken = rig.record_path("spawned.1");
    assert!(
        fs::write(&broken, "not a record\n").is_ok(),
        "a record file"
    );
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            fs::set_permissions(&broken, fs::Permissions::from_mode(0o000)).is_ok(),
            "an unreadable record"
        );
    }
    rig.record("spawned.2", &pane, "tok-1", 0, base - 100);

    let delivered = rig.watch_until(|| rig.delivered().contains("brief-retry|waiting|"));
    assert!(
        delivered,
        "the live brief was never attempted, so damage ate the cycle's attempt: {:?}",
        rig.delivered()
    );
    // And the damage really did persist across those cycles, so the delivery
    // above happened WITH it present rather than after it was cleared.
    assert!(
        broken.exists(),
        "the fixture's damage did not persist, so this pin proved nothing"
    );
    assert!(
        !rig.dir.join("brief-retry.spawned.1.rec.damaged").exists(),
        "a young unreadable record must not be destroyed"
    );
}

/// THE ORDER CLAIM, pinned at its source so a reorder of `deliver` goes RED
/// rather than silent.
///
/// The retry re-arms its record — giving the seat another attempt — only for
/// the five refusals that PROVE nothing was staged. That proof is not a
/// property of the `Failure` values; it is a property of WHERE `deliver`
/// returns them. `DeadPane`, `Obscured` and `Lock` are decided before anything
/// is composed, and `Abandoned` and `NotComposed` before the first key reaches
/// the pane. If any of those moved below the first `send_key`, re-arming would
/// silently become a way to paste one brief twice, and nothing else in this
/// suite would notice — the tests would all still pass, and the bug would be a
/// duplicate brief in someone's pane weeks later.
///
/// So this reads the shipped source and asserts the seam itself.
#[test]
fn every_prestage_refusal_is_decided_before_the_first_key_reaches_the_pane() {
    let source = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("l3_services")
            .join("deliver.rs"),
    )
    .expect("the deliver source should read");
    // Each body ends at the next top-level item, so nothing below the named
    // function can satisfy an ordering this test is asserting about it.
    let body_of = |head: &str| {
        let start = source
            .find(head)
            .unwrap_or_else(|| panic!("{head} definition"));
        let rest = &source[start + 1..];
        let end = rest
            .find("\n}\n")
            .map_or(rest.len(), |at| at + "\n}\n".len());
        &rest[..end]
    };
    // The public `deliver` hands every delivery to `deliver_checked`, which
    // hands it to `deliver_with` under the policy its guard names; `deliver_with`'s
    // body holds the ordering. A key or read of either entry's own would come
    // before every refusal below, so neither may touch the transport at all.
    let entry = body_of("\npub fn deliver(");
    assert!(
        entry.contains("deliver_checked(request, None, false, err)")
            && !entry.contains("transport::"),
        "deliver must only delegate to deliver_checked; the pin is stale"
    );
    let checked = body_of("\npub(crate) fn deliver_checked(");
    assert!(
        checked.contains("deliver_with(request, guard, locked, policy, err)")
            && !checked.contains("transport::"),
        "deliver_checked must only delegate to deliver_with; the pin is stale"
    );
    // The dead-pane and the obscured refusals are read by `pre_input_refusal`
    // and answered by `pre_input_failure`, both called from `unstored_refusal`;
    // the lock refusal is decided in `store_and_lock`. None of them presses a
    // key, and the two liveness helpers touch no transport at all.
    let unstored = body_of("\nfn unstored_refusal(");
    assert!(
        unstored.contains("pre_input_refusal(")
            && unstored.contains("pre_input_failure(")
            && !unstored.contains("transport::send_key("),
        "unstored_refusal must refuse a dead or obscured pane without a key; the pin is stale"
    );
    let read = body_of("\nconst fn pre_input_refusal(");
    assert!(
        read.contains("PaneLiveness::Dead => Some(LivenessRefusal::Dead)")
            && read.contains("PaneLiveness::Obscured => Some(LivenessRefusal::Obscured)")
            && !read.contains("transport::"),
        "pre_input_refusal must refuse a dead and an obscured pane; the pin is stale"
    );
    for (helper, refusal, no_key) in [
        (
            "\nfn pre_input_failure(",
            "Ok(Failure::DeadPane)",
            "transport::",
        ),
        (
            "\nfn pre_input_failure(",
            "Ok(Failure::Obscured)",
            "transport::",
        ),
        (
            "\nfn store_and_lock(",
            "Failure::Lock",
            "transport::send_key(",
        ),
    ] {
        let decided = body_of(helper);
        assert!(
            decided.contains(refusal) && !decided.contains(no_key),
            "{helper} must decide {refusal} without {no_key}; the pin is stale"
        );
    }
    let body = body_of("\nfn deliver_with(");

    let at = |needle: &str| {
        body.find(needle)
            .unwrap_or_else(|| panic!("deliver_with must still contain {needle}; the pin is stale"))
    };
    // The FIRST key that reaches the pane. Everything a retry may re-arm on
    // has to be decided above this line.
    let first_key = at("transport::send_key(");
    for (refusal, what) in [
        ("unstored_refusal(", "the dead-pane and obscured refusals"),
        ("store_and_lock(", "the lock refusal"),
        ("quiet_or_abandoned(", "the abandoned decision"),
        (
            "launch_recheck(",
            "the composed re-check that yields NotComposed",
        ),
    ] {
        assert!(
            at(refusal) < first_key,
            "{what} must be decided BEFORE the first key reaches the pane, or a \
             brief-retry re-arm can paste the same brief twice"
        );
    }
    // And the submit is later still, so an unconfirmed submit is never in the
    // re-armable set.
    assert!(
        first_key < at("match submit("),
        "the submit must follow the first key"
    );
}

/// THE INVARIANT ITSELF, through the REAL leg into a REAL pane.
///
/// Every other arm here drives the daemon with a scripted `send`, which can
/// prove that a delivery was ATTEMPTED and nothing more. The slice's claim is
/// stronger than that: the brief arrives byte-identical to what `spawn` would
/// have pasted, with `provenance::brief(<original spawner>)` as its first line.
/// Only a real tool pane can answer what was actually received, so this arm
/// runs the shipped helper against one and reads the bytes back out.
///
/// It carries four pins on one fixture, because they are four faces of the
/// same delivery: the BYTES, the authority line, the cleanup, and the ledger.
/// And it carries the forgery bound through the real path — a caller who names
/// the retry action supplies text on argv and an actor in the environment, and
/// NEITHER may reach the pane.
#[test]
fn the_real_leg_pastes_the_record_verbatim_under_the_spawners_own_authority() {
    let rig = super::deliver::Rig::new("briefleg", "claude", 0);
    let body = "do the thing\n\nand reply when it is done";
    let marker = ae::provenance::brief("lead");
    // The record names the rig's own pane and the launch token its meta
    // carries, so the gate's incarnation check passes on facts, not fixture.
    //
    // The body carries NO marker, exactly as `spawn` stores it: the first line
    // is stamped by the one provenance owner inside `deliver`, from the actor
    // the record names. That is what makes the marker impossible to forge
    // through the record — and it is asserted below, on what the pane got.
    let record = format!(
        "brief-retry 1\nslot=main\nreference=spawn-main\npane={}\nlaunch_id=tok-rig\n\
         actor=lead\nattempts=0\ncreated={}\nphase=armed\nbody\n{body}",
        rig.pane,
        now() - 30,
    );
    assert!(
        fs::write(rig.dir.join("brief-retry.main.rec"), &record).is_ok(),
        "a planted record"
    );
    assert!(
        fs::write(rig.dir.join("undelivered.tui.txt"), body).is_ok(),
        "the preserved brief spawn left behind"
    );

    // THE FORGERY ATTEMPT rides the very call that triggers the retry: a
    // message on argv, and an actor in the environment.
    let (code, stderr) = rig.run(
        ae::cli::SEND,
        &["tui", "INJECTED-BY-THE-CALLER"],
        &[
            ("_AE_EVENT_ACTION", "brief-retry"),
            ("AE_SENDER_OVERRIDE", "impostor"),
        ],
    );
    assert_eq!(code, Some(0), "the retry should deliver: {stderr}");

    // 1. THE BYTES: exactly the marker line and the record's body.
    let received = rig.submitted();
    assert_eq!(
        received.trim_end(),
        format!("{marker}\n{body}"),
        "the pane must receive the record verbatim"
    );
    // 2. THE FORGERY BOUND, proven where it matters — at the pane.
    assert!(
        !received.contains("INJECTED-BY-THE-CALLER") && !received.contains("impostor"),
        "no caller-supplied text or actor may reach the pane: {received}"
    );
    // 3. THE CLEANUP: a delivered brief leaves neither record nor preserved
    // file, so nothing invites a second, manual send.
    assert!(
        !rig.dir.join("brief-retry.main.rec").exists(),
        "a delivered record is removed"
    );
    assert!(
        !rig.dir.join("undelivered.tui.txt").exists(),
        "a delivered brief's preserved file is removed"
    );
    // 4. THE LEDGER names the SPAWNER, never the watchdog and never the
    // caller who triggered the retry.
    let events = rig.events();
    assert!(
        events.contains("\"action\":\"brief-delivered\"") && events.contains("\"actor\":\"lead\""),
        "the delivery is recorded under the spawner's own name: {events}"
    );
    assert!(
        !events.contains("impostor"),
        "the forged actor must not reach the ledger either: {events}"
    );
}

/// THE APPEND AND THE RENAME ARE TWO STEPS. A give-up whose `ref` names the
/// destination the cycle is ABOUT to choose is the durable proof the record
/// was already announced: the append is skipped and only the rename happens.
/// The pin plants exactly that state — a damaged record at the live name and
/// a give-up with ref = the plain destination — and requires the record to be
/// renamed with the event count UNCHANGED. On the unfixed tree the rename and
/// a second, ref-less emit both happen, so the count goes to 2: RED.
#[test]
fn a_give_up_already_recorded_for_a_destination_is_not_repeated() {
    let rig = Rig::new("giveup-once");
    let pane = rig.pane();
    rig.seat(&pane, "tok-1");
    rig.recording_send();
    let dest = rig.dir.join("brief-retry.spawned.1.rec.damaged");
    assert!(
        fs::write(rig.record_path("spawned.1"), "not a record at all\n").is_ok(),
        "a damaged record at the live name"
    );
    let referred = format!("\"ref\":\"{}\"", dest.display());
    let accounted = format!(
        "{{\"ts\":\"2026-09-24T12:00:00Z\",\"actor\":\"watchdog\",\"action\":\"brief-gave-up\",\
         \"target\":\"scribe\",\"ref\":\"{}\",\
         \"summary\":\"brief record damaged (record does not begin with its version line) — \
         given up; the record goes to {}; the brief is preserved at undelivered.scribe.txt\"}}\n",
        dest.display(),
        dest.display()
    );
    assert!(
        fs::write(rig.dir.join("events.jsonl"), accounted).is_ok(),
        "the give-up the killed cycle appended before its rename"
    );

    let moved = rig.watch_until(|| dest.exists() && !rig.record_path("spawned.1").exists());
    let ledger = rig.events();
    assert!(moved, "the announced record was never renamed: {ledger}");
    assert_eq!(
        ledger.matches("\"action\":\"brief-gave-up\"").count(),
        1,
        "the announced destination carries exactly one give-up: {ledger}"
    );
    assert!(
        ledger.contains(&referred),
        "the give-up names the destination: {ledger}"
    );
}

/// THE ORDER IS THE PROOF: the give-up is durable BEFORE the rename. With the
/// ledger made unappendable (chmod 0444; the container read still works), a
/// correct cycle cannot record the give-up and therefore must NOT rename: the
/// record stays at the live name for the next cycle to retry, and the failure
/// is said on stderr. On the unfixed tree the rename happens FIRST and the
/// swallowed emit then fails after it — exactly the silent give-up of #164.
#[test]
fn a_failed_append_leaves_the_record_where_it_is() {
    use std::os::unix::fs::PermissionsExt as _;

    let rig = Rig::new("giveup-order");
    let pane = rig.pane();
    rig.seat(&pane, "tok-1");
    rig.recording_send();
    assert!(
        fs::write(rig.record_path("spawned.1"), "not a record at all\n").is_ok(),
        "a damaged record at the live name"
    );
    let events = rig.dir.join("events.jsonl");
    assert!(fs::write(&events, "").is_ok(), "an empty ledger");
    assert!(
        fs::set_permissions(&events, fs::Permissions::from_mode(0o444)).is_ok(),
        "an unappendable ledger"
    );

    let said = rig.watch_until(|| {
        fs::read_to_string(rig.scratch.join("daemon-err"))
            .unwrap_or_default()
            .contains("not recorded")
    });
    let _ = fs::set_permissions(&events, fs::Permissions::from_mode(0o644));
    let daemon_err = fs::read_to_string(rig.scratch.join("daemon-err")).unwrap_or_default();
    let ledger = rig.events();
    assert!(
        said,
        "the failed append was never said out loud: {daemon_err}"
    );
    assert!(
        rig.record_path("spawned.1").exists(),
        "the record must stay at the live name when the give-up could not be recorded: {ledger}"
    );
    assert!(
        !rig.dir.join("brief-retry.spawned.1.rec.damaged").exists(),
        "nothing may be renamed before its give-up is durable: {ledger}"
    );
    assert!(
        !ledger.contains("brief-gave-up"),
        "a failed append must not leave an event: {ledger}"
    );
}
