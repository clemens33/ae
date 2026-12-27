//! The notice of an effort step while another delivery holds the pane. Oracle: the
//! brief noticelock and its rulings 1 and 2. `ctxpush_spec` pins ruling 3: the other
//! callers of the same delivery still do not wait for the lock.
//!
//! The seat was really restarted and its step is reserved, so one direct leg settles
//! the step and sends the notice. The test holds the send lock of the pane before that
//! leg starts, as a delivery in its proof does. No outcome depends on a race.

use super::*;

/// Shorter than the proof time of another notice (10 s), so a wait that covers the
/// proof time also covers this hold.
const HOLD: Duration = Duration::from_secs(8);
/// The longest wait for a held pane: the proof time (10 s) and a small margin (2 s).
const WAIT_LIMIT: Duration = Duration::from_secs(12);
/// What a loaded host may add between two readings of this test.
const HOST: Duration = Duration::from_secs(3);
/// "At once": a whole leg on a free pane takes about one second.
const AT_ONCE: Duration = HOST;
/// A delivery on a free pane, with its own proof time, and room for a loaded host.
const DELIVERY: Duration = Duration::from_secs(20);
/// Long enough to show a second paste, if there is one.
const SETTLE: Duration = Duration::from_secs(2);

/// A seat that runs again at the lower effort, with the step down reserved and not yet
/// settled; the key of its episode.
fn reserved(tag: &str) -> (Seat, i64) {
    let seat = setup(tag, "claude", "xhigh", "auto_effort = on");
    let rig = &seat.rig;
    let old = rig.tool_pid(&rig.main_pane, seat.tool).expect("first PID");
    rig.kill_tools(&rig.main_pane);
    rig.start(&rig.main_pane, "main", seat.tool);
    let new = rig.tool_pid(&rig.main_pane, seat.tool).expect("second PID");
    assert_ne!(old, new, "premise: a real restart");
    std::fs::write(rig.scratch.join("live-effort"), "high\n").expect("the lower effort");
    until(rig, || rig.capture(&rig.main_pane).contains("(high)"));
    quota(&seat, 85.0, 20.0);
    let ep = open_episode(&seat, false);
    let at = Timestamp::from_epoch(ep);
    let mut journal = rig.events();
    writeln!(
        journal,
        r#"{{"ts":"{at}","actor":"watchdog","action":"effort-reserved","target":"lead","target_slot":"main","target_session":"{}","target_session_id":"{SID}","ref":"{ep}-down","summary":"xhigh->high"}}"#,
        rig.session
    )
    .expect("the reservation");
    std::fs::write(rig.dir.join("events.jsonl"), journal).expect("the reserved episode");
    let record = format!(
        "v1 restart-down slot:main base:xhigh low:high at:80 ep:{ep} sid:{SID} agent:lead tool:claude launch:{} pid:{old} conv:{CONV} profile:fake-effort-base client:- model:opus win:weekly_all/~/10080/{ep}/{}",
        rig.meta_row("launch_id.main"),
        ep + 86_400
    );
    assert!(
        Record::parse(&record).is_ok(),
        "premise: a well-formed record: {record}"
    );
    put_row(rig, "effort.main", &record);
    assert_eq!(told(rig), 0, "premise: no notice yet");
    (seat, ep)
}

/// The file every delivery to the pane of the seat locks.
fn pane_lock(rig: &Rig) -> PathBuf {
    let locks = rig.dir.parent().expect("the sessions").join(".locks");
    std::fs::create_dir_all(&locks).expect("the lock directory");
    locks.join(format!("send-lock-{}", rig.main_pane.replace('%', "_")))
}

/// Hold the pane as another delivery does, until the file is dropped.
fn hold_pane(rig: &Rig) -> std::fs::File {
    ae::store::lock(&pane_lock(rig), Duration::ZERO).expect("the pane is free before")
}

/// The leg as the watchdog starts it, still running. Its words go to `leg-err`.
fn start_leg(seat: &Seat, ep: i64) -> super::super::cli::OwnedChild {
    let rig = &seat.rig;
    let log = std::fs::File::create(rig.scratch.join("leg-err")).expect("the log of the leg");
    super::super::cli::ae()
        .arg("_auto-effort")
        .arg(&rig.dir)
        .args(["main", &ep.to_string()])
        .env("HOME", rig.scratch.join("home"))
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .spawn()
        .expect("the real effort leg")
}

/// How many effort notices the tool in the pane has read.
fn told(rig: &Rig) -> usize {
    rig.received().matches("⟦ae:ctx⟧").count()
}

fn world(rig: &Rig) -> String {
    format!(
        "events:\n{}\nreceived:\n{}\nleg:\n{}",
        rig.events(),
        rig.received(),
        std::fs::read_to_string(rig.scratch.join("leg-err")).unwrap_or_default()
    )
}

fn within(rig: &Rig, what: &str, limit: Duration, mut met: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !met() {
        assert!(
            Instant::now() < deadline,
            "not within {limit:?}: {what}\n{}",
            world(rig)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The leg proves the restart in at most 20 s and journals the step.
fn applied_step(rig: &Rig) {
    within(rig, "the step is applied", Duration::from_secs(25), || {
        !records(rig, "effort-applied").is_empty()
    });
}

/// The leg ends well: what happened to its step and notice is no failure of the leg.
fn ends(rig: &Rig, leg: &mut super::super::cli::OwnedChild, limit: Duration) {
    let mut status = None;
    within(rig, "the leg ends", limit, || {
        status = leg.try_wait().expect("the leg answers");
        status.is_some()
    });
    assert!(
        status.is_some_and(|status| status.success()),
        "{status:?}\n{}",
        world(rig)
    );
}

/// The records that say that a notice was not delivered. Their action is free: a
/// watchdog row `effort-*` is part of the episode, and [`stays_applied`] reads that.
fn undelivered(rig: &Rig) -> Vec<Event> {
    rig.complete_events()
        .lines()
        .map(|line| Event::parse_line(line).expect("valid audit journal"))
        .filter(|event| {
            let summary = event.summary.as_deref().unwrap_or_default();
            summary.contains("not delivered")
        })
        .collect()
}

/// The seat was told once, in the words of a step down, and no record denies it.
fn is_told_once(rig: &Rig) {
    std::thread::sleep(SETTLE);
    assert_eq!(told(rig), 1, "exactly one effort notice\n{}", world(rig));
    let notice = rig.received();
    assert!(
        notice.contains("profile") && notice.contains("ae reseat"),
        "the notice of the step down: {notice}"
    );
    let denied = undelivered(rig);
    assert!(
        denied.is_empty(),
        "a delivered notice has no such record: {denied:?}"
    );
}

/// The step stays applied once, whatever happened to its notice.
fn stays_applied(rig: &Rig) {
    assert_eq!(records(rig, "effort-applied").len(), 1, "{}", world(rig));
    let stored = ae::effort::stored(rig.meta().as_bytes(), "main");
    assert!(
        matches!(stored, Stored::Present(ref record) if record.state == ae::effort::State::Applied),
        "{stored:?}"
    );
    let events: Vec<_> = rig
        .complete_events()
        .lines()
        .map(|line| Event::parse_line(line).expect("valid audit journal"))
        .collect();
    let key = ae::events::SessionKey::new(&rig.session, SID);
    let fold = ae::effort::fold(&events, key, "main", "lead");
    assert!(
        matches!(fold, Fold::Open(ref open) if open.down == Leg::Done(transition(false))),
        "the episode still reads as one step down: {fold:?}"
    );
}

/// Control: nothing holds the pane, so the notice does not use the time of the bound.
#[test]
fn a_free_pane_gets_the_effort_notice_at_once_and_only_once() {
    let (seat, ep) = reserved("nlfree");
    let rig = &seat.rig;
    let mut leg = start_leg(&seat, ep);
    applied_step(rig);
    within(rig, "the notice", AT_ONCE, || told(rig) > 0);
    ends(rig, &mut leg, DELIVERY);
    is_told_once(rig);
    stays_applied(rig);
    assert!(
        pane_lock(rig).exists(),
        "premise of this file: a delivery to the pane locks this file"
    );
}

/// The invariant: the notice waits before its first byte and arrives once.
#[test]
fn an_effort_notice_waits_for_the_delivery_that_holds_the_pane() {
    let (seat, ep) = reserved("nlwait");
    let rig = &seat.rig;
    let held = hold_pane(rig);
    let before = rig.received();
    let mut leg = start_leg(&seat, ep);
    applied_step(rig);
    let release = Instant::now() + HOLD;
    while Instant::now() < release {
        assert_eq!(rig.received(), before, "no byte into a held pane");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(held);
    within(rig, "the notice after the release", AT_ONCE, || {
        told(rig) > 0
    });
    ends(rig, &mut leg, DELIVERY);
    is_told_once(rig);
    let after = rig.received();
    // A later leg of the same episode has nothing more to say.
    let mut later = start_leg(&seat, ep);
    ends(rig, &mut later, DELIVERY);
    is_told_once(rig);
    assert_eq!(rig.received(), after, "no byte from a later leg");
    stays_applied(rig);
}

/// The other half: the wait is bounded, and the journal says that the seat was not told.
#[test]
fn an_effort_notice_that_cannot_be_delivered_leaves_one_record() {
    let (seat, ep) = reserved("nlnever");
    let rig = &seat.rig;
    let held = hold_pane(rig);
    let before = rig.received();
    let mut leg = start_leg(&seat, ep);
    applied_step(rig);
    ends(rig, &mut leg, WAIT_LIMIT + HOST);
    drop(held);
    std::thread::sleep(SETTLE);
    assert_eq!(rig.received(), before, "no byte into a held pane");
    let rows = undelivered(rig);
    assert_eq!(rows.len(), 1, "exactly one durable record\n{}", world(rig));
    let row = &rows[0];
    assert_eq!(row.actor, "watchdog");
    assert!(
        ae::watchdog::event_is_addressed_to(row, &rig.session, "main", "lead"),
        "the record names the seat: {row:?}"
    );
    let reference = row.reference.as_deref().unwrap_or_default();
    assert!(
        reference.contains(&ep.to_string()),
        "the record names the episode: {row:?}"
    );
    let summary = row.summary.as_deref().unwrap_or_default();
    assert!(
        summary.contains("effort") && summary.contains("xhigh->high"),
        "the record names the effort step: {row:?}"
    );
    stays_applied(rig);
}
