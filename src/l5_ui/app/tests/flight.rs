//! An ask in flight must not stop the app: the loop goes on drawing and taking
//! keys while the delivery waits on its seat, the outcome lands when it ends,
//! and the kept draft is cleared only by a sent ask.

use super::super::route::route_spec::{self as spec, LEAD_BUSY, TO_LEAD};
use super::*;
use std::path::Path;
use std::sync::{Mutex, mpsc};

use std::sync::Arc;

/// How long a held delivery waits for its release before it gives up.
const HOLD: Duration = Duration::from_secs(5);

/// What a delivery that submitted nothing says on its error stream.
const SAYS: &str = "notice UNCONFIRMED: nothing was submitted; re-send";

/// How long the loop may take to hand an ask over and be itself again.
const PROMPT: Duration = Duration::from_secs(2);

/// A delivery the test holds: it says its request id on `entered` when it
/// begins, then waits for `release`; `lands` is the journal it writes before
/// it ends, as the helpers' own path writes the ask it carried.
struct Gate {
    entered: mpsc::Receiver<String>,
    release: mpsc::Sender<()>,
}

fn hold(app: &mut App, lands: Option<PathBuf>, says: &'static str) -> Gate {
    let (said, entered) = mpsc::channel();
    let (release, wait) = mpsc::channel::<()>();
    let (said, wait) = (Mutex::new(said), Mutex::new(wait));
    app.carry = Arc::new(move |ask: crate::console::term::Carry| {
        let id = ask.id().to_owned();
        let _ = said.lock().unwrap().send(id.clone());
        let _ = wait.lock().unwrap().recv_timeout(HOLD);
        if let Some(dir) = &lands {
            crate::store::open(dir)
                .append_event(&ask_event(&id))
                .unwrap();
        }
        says.to_owned()
    });
    Gate { entered, release }
}

/// The console's ask `id` to `lead`, as the helpers' tracked path records it.
fn ask_event(id: &str) -> String {
    format!(
        r#"{{"ts":"2026-10-15T06:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{id}","target_slot":"main","target_session":"api","target_server":"/t","target_pane":"%1","target_session_uuid":"{ID}","summary":"q"}}
"#
    )
}

/// `root`'s home `api` recorded on a named tmux server, as an ask needs.
fn served(root: &Root) {
    let path = root.0.join("sessions/api/meta");
    let bytes = crate::meta::read_bytes(&root.0.join("sessions/api")).unwrap();
    let meta = String::from_utf8(bytes).unwrap();
    std::fs::write(
        &path,
        format!("{meta}tmux_server_kind=name\ntmux_server=fixture\n"),
    )
    .unwrap();
}

/// Enter `line` in the writing composer.
fn entered(app: &mut App, line: &str, at: Instant) {
    for key in [Key::Text(line.as_bytes().to_vec()), Key::Enter] {
        assert_eq!(app.compose(key, at), Some(()));
    }
}

/// The loop's own debts, settled until `done` holds or the wait is over.
fn pump(app: &mut App, done: impl Fn(&App) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        let _ = app.owed();
        if done(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn sent(app: &App) -> bool {
    app.settling.as_ref().is_some_and(|s| s.word == "sent")
}

fn said(app: &App, word: &str) -> bool {
    app.notices.iter().any(|(_, item)| item.body.contains(word))
}

/// The published item record carrying these exact addressed words.
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture reads its private draft directory and checks exact record bytes"
)]
fn kept_item(dir: &Path, words: &[u8]) -> PathBuf {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .and_then(|name| crate::store::console_draft_instance(name.to_str()?))
                .is_some()
                && std::fs::read(path).is_ok_and(|bytes| bytes == words)
        })
        .expect("addressed item record exists")
}

fn paused_unknown(row: &crate::console::waiting::RowView) -> bool {
    let id = &row.id;
    row.words
        == format!(
            "paused: the message before may have landed (unknown) — check lead; /close {id} or /retry {id}"
        )
}

/// The loop hands an ask to its delivery and is itself again at once: the
/// hint row says the ask is on its way, a key is taken meanwhile, and the
/// outcome lands, with the kept draft cleared, only when the delivery ends.
#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture waits for removal of its exact private draft record"
)]
fn an_ask_in_flight_does_not_stop_the_loop_and_its_outcome_lands_when_it_ends() {
    let root = Root::new("flight-loop");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(dir.clone()), "");
    entered(&mut app, "hello", at);
    let begun = Instant::now();
    let owed = app.owed();
    let took = begun.elapsed();
    assert!(took < PROMPT, "the loop was held for {took:?} by one ask");
    assert!(owed, "handing the ask over owes a frame");
    let id = gate
        .entered
        .recv_timeout(PROMPT)
        .expect("the delivery began");
    assert_eq!(app.note().as_deref(), Some("sending to lead…"));
    assert!(!sent(&app), "nothing is said before the delivery ends");
    let record = kept_item(&dir, b"@lead hello");
    // The loop still takes keys and draws.
    assert_eq!(app.compose(Key::Text(b"next".to_vec()), at), Some(()));
    assert_eq!(drafted(&app), "next");
    assert!(framed(&mut app).contains("next"));
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, sent), "the outcome landed: {id}");
    assert!(
        pump(&mut app, |_| !record.exists()),
        "a sent ask clears the kept draft"
    );
    assert_eq!(
        drafted(&app),
        "next",
        "the line typed meanwhile is untouched"
    );
    assert_eq!(app.note().as_deref(), Some("sent"));
}

/// A second Enter queues behind the first flight and both asks land once.
#[test]
fn a_second_ask_while_one_is_in_flight_waits_and_neither_is_delivered_twice() {
    let root = Root::new("flight-twice");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(dir.clone()), "");
    entered(&mut app, "one", at);
    assert!(app.deliver());
    let first = gate.entered.recv_timeout(PROMPT).expect("the first began");
    entered(&mut app, "two", at);
    let begun = Instant::now();
    assert!(app.deliver());
    assert!(begun.elapsed() < PROMPT, "the handoff was not prompt");
    assert!(pump(&mut app, |app| app.rows.iter().any(|row| {
        row.id != first && row.seat == "lead" && row.words == "queued (1 ahead, waiting: ready)"
    })));
    assert!(drafted(&app).is_empty(), "the second Send is accepted");
    assert!(
        gate.entered.try_recv().is_err(),
        "a second delivery began beside the first"
    );
    gate.release.send(()).unwrap();
    let second = gate.entered.recv_timeout(PROMPT).expect("the second began");
    assert!(pump(&mut app, sent), "the first ask still lands");
    assert_eq!(app.settling.as_ref().unwrap().id, first);
    assert_ne!(second, first);
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, |app| {
        app.settling
            .as_ref()
            .is_some_and(|s| s.word == "sent" && s.id == second)
    }));
    let journal = crate::store::open(&dir).complete_records();
    let asks: Vec<_> = String::from_utf8_lossy(&journal)
        .lines()
        .filter_map(|line| crate::events::Event::parse_line(line).ok())
        .filter(|event| event.action == "ask")
        .filter_map(|event| event.reference)
        .collect();
    assert_eq!(asks, [first, second]);
}

/// An ask whose delivery leaves no record keeps its draft and is told in
/// the lane, whenever the delivery ends.
#[test]
fn an_unrecorded_delivery_keeps_the_draft_and_says_so_when_it_ends() {
    let root = Root::new("flight-unknown");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, None, SAYS);
    entered(&mut app, "lost", at);
    let begun = Instant::now();
    assert!(app.deliver());
    assert!(begun.elapsed() < PROMPT, "the loop was held");
    let id = gate
        .entered
        .recv_timeout(PROMPT)
        .expect("the delivery began");
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, |app| said(app, "no record of it")));
    assert!(pump(&mut app, |app| app
        .rows
        .iter()
        .any(|row| row.id == id && paused_unknown(row))));
    assert!(
        said(&app, SAYS),
        "the delivery's own words are shown: {:?}",
        app.notices
    );
    let _record = kept_item(&dir, b"@lead lost");
    assert!(!sent(&app));
}

/// Whether the console admission lock of `root`'s home is free right now.
fn admission_free(root: &Root) -> bool {
    // Tried, never waited for: the lock is the flight's for as long as it lasts.
    let lock = root.0.join("sessions/api/.console-admission.lock");
    crate::store::lock(&lock, Duration::ZERO).is_ok()
}

/// Whether another writer could take session `api`'s writer lease right now:
/// tried without waiting, and dropped at once.
fn lease_free(root: &Root) -> bool {
    crate::store::open(&root.0.join("sessions/api"))
        .console_writer()
        .is_ok()
}

/// The lease and the admission lock an ask went out under are the flight's
/// until the delivery ends, whatever happens to the writing meanwhile: a stop
/// of the writing ends nothing in flight, no other writer is admitted beside
/// it, the writing may start again without being refused by its own flight,
/// and the outcome still lands, both locks free again, a new ask admitted
/// after it.
#[test]
fn a_released_lease_stays_held_by_the_flight_and_both_locks_are_held_until_it_lands() {
    let root = Root::new("flight-release");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(dir.clone()), "");
    entered(&mut app, "one", at);
    assert!(app.deliver());
    gate.entered.recv_timeout(PROMPT).expect("the first began");
    assert!(!admission_free(&root), "the flight holds the admission");
    assert!(app.blocker(Instant::now()).is_some(), "a restart waits");
    assert!(!lease_free(&root), "the writing holds the lease");
    app.write(false);
    assert!(!app.composing(), "the writing stopped");
    assert!(!admission_free(&root), "released writing frees nothing");
    assert!(!lease_free(&root), "the flight still holds the lease");
    // The same app writes the session again: its own flight does not refuse it.
    let _ = writing(&mut app);
    assert!(
        app.held.is_none(),
        "refused by its own flight: {:?}",
        app.held
    );
    app.write(false);
    assert!(!lease_free(&root), "the flight holds the lease through it");
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, sent), "the outcome landed after the release");
    assert!(admission_free(&root), "the landed flight let the lock go");
    assert!(lease_free(&root), "the landed flight let the lease go");
    // And the app writes again: the next ask is admitted and carried.
    let at = writing(&mut app);
    entered(&mut app, "two", at);
    assert!(app.deliver());
    gate.entered.recv_timeout(PROMPT).expect("the next began");
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, sent));
}

/// The lease a flight keeps is its own incarnation's. A session replaced under
/// the same name while the ask is in flight has a lease of its own, and the
/// new window may compose and queue despite its held lease. Its attempt waits
/// for the replacement's own lease after the old attempt ends.
#[test]
fn a_replaced_session_is_never_entered_through_the_old_flights_lease() {
    let root = Root::new("flight-replaced");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, None, "");
    entered(&mut app, "one", at);
    assert!(app.deliver());
    let first_id = gate.entered.recv_timeout(PROMPT).expect("the first began");
    assert!(!lease_free(&root), "the first attempt holds its old lease");
    app.write(false);
    // Another incarnation under the same name: a new directory, a new id.
    let new_id = ID.replace("1234", "bbbb");
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    meta(&root, &new_id, "colead");
    served(&root);
    app.ids.insert("api".to_owned(), new_id);
    let rival = crate::store::open(&dir)
        .console_writer()
        .expect("the replacement's lease is its own: the old flight holds an unlinked file");
    app.take(Reading::Owner, Instant::now());
    app.write(true);
    assert!(app.composing(), "S2 rival lease never refuses composing");
    assert!(app.held.is_none());
    entered(&mut app, "two", Instant::now());
    assert!(app.deliver());
    assert!(drafted(&app).is_empty(), "the second Send is accepted");
    gate.release.send(()).unwrap();
    assert!(
        pump(&mut app, |app| app.rows.iter().any(|row| {
            row.id != first_id && row.words == "queued (0 ahead, waiting: held)"
        })),
        "the second Send waits for the replacement's held lease"
    );
    assert!(gate.entered.try_recv().is_err());
    drop(rival);
    let second_id = gate
        .entered
        .recv_timeout(PROMPT)
        .expect("replacement delivery began");
    assert_ne!(first_id, second_id, "the replacement attempts its own Send");
    assert!(
        !lease_free(&root),
        "new Flight holds the replacement's lease"
    );
    gate.release.send(()).unwrap();
    assert!(
        pump(&mut app, |_| lease_free(&root)),
        "the replacement attempt releases its own lease"
    );
}

/// A line the queue refuses was never taken: the lane gives the refusal, not
/// that the message waits for the limit.
#[test]
fn a_refused_line_to_a_limited_seat_does_not_say_that_it_waits() {
    let root = Root::new("flight-limit-refused");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    app.world.sessions[0].agents = vec![crate::digest::AgentEntry {
        name: "lead".to_owned(),
        reason: Some(crate::attention::Reason::Limit),
        ..crate::digest::AgentEntry::default()
    }];
    app.recovery.queue().quit_pressed(Instant::now());
    entered(&mut app, "@lead hello", at);
    assert!(app.deliver());
    assert_eq!(drafted(&app), "@lead hello");
    let said: Vec<&str> = app.notices.iter().map(|(_, n)| n.body.as_str()).collect();
    assert!(said.contains(&"not queued: ae is quitting"), "{said:?}");
    assert!(
        !said.iter().any(|n| n.contains("message waits")),
        "{said:?}"
    );
}

/// `/close` needs the admission an ask in flight holds: refused by name, then
/// served once the ask landed.
#[test]
fn close_while_an_ask_is_in_flight_is_refused_by_name_and_works_after() {
    let root = Root::new("flight-close");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(dir.clone()), "");
    entered(&mut app, "one", at);
    assert!(app.deliver());
    gate.entered.recv_timeout(PROMPT).expect("the first began");
    let line = app.close(None);
    assert!(line.contains("still being delivered"), "{line}");
    assert!(line.starts_with("refused: "), "{line}");
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, sent));
    let line = app.close(None);
    assert!(!line.contains("still being delivered"), "{line}");
}

/// A quit waits for the ask in flight, at most its bound, and says what it
/// awaits; a flight that ended on its own costs nothing.
#[test]
fn a_quit_waits_for_the_flight_within_its_bound_and_says_so() {
    let root = Root::new("flight-quit");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(dir.clone()), "");
    entered(&mut app, "one", at);
    assert!(app.deliver());
    gate.entered.recv_timeout(PROMPT).expect("the first began");
    let first_record = kept_item(&dir, b"@lead one");
    let mut told = Vec::new();
    let begun = Instant::now();
    app.finish_flight(&mut told, Duration::from_millis(150))
        .unwrap();
    let waited = begun.elapsed();
    let told = String::from_utf8(told).unwrap();
    assert!(waited >= Duration::from_millis(150), "{waited:?}");
    assert!(
        waited < PROMPT,
        "the bound did not bound the wait: {waited:?}"
    );
    assert!(told.contains("finishing the delivery to lead"), "{told}");
    assert!(told.contains("was not over"), "{told}");
    // A delivery that ends inside the bound is waited for, not abandoned.
    gate.release.send(()).unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    while !admission_free(&root) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(admission_free(&root), "the first delivery ended");
    assert!(pump(&mut app, sent), "the first outcome landed");
    assert!(
        pump(&mut app, |_| matches!(
            crate::store::source_presence(&first_record),
            crate::store::SourcePresence::Absent
        )),
        "the first record was removed"
    );
    drop(app);
    let (mut app, _reader) = housed(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(dir.clone()), "");
    entered(&mut app, "two", at);
    assert!(app.deliver());
    gate.entered.recv_timeout(PROMPT).expect("the second began");
    let release = gate.release.clone();
    let late = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        release.send(()).unwrap();
    });
    let mut told = Vec::new();
    app.finish_flight(&mut told, Duration::from_secs(4))
        .unwrap();
    late.join().unwrap();
    let told = String::from_utf8(told).unwrap();
    assert!(told.contains("finishing the delivery"), "{told}");
    assert!(!told.contains("was not over"), "{told}");
    // No flight, no words.
    let mut told = Vec::new();
    app.finish_flight(&mut told, Duration::from_secs(4))
        .unwrap();
    assert!(told.is_empty());
}

/// A delivery thread that dies lands as an unrecorded ask in the words of
/// what happened, its lock freed and its draft kept: nothing is claimed sent.
#[test]
fn a_delivery_that_dies_lands_as_unrecorded_and_frees_the_lock() {
    let root = Root::new("flight-panic");
    let dir = root.0.join("sessions").join("api");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    app.carry = std::sync::Arc::new(|_| panic!("the delivery died"));
    entered(&mut app, "doomed", at);
    assert!(app.deliver());
    assert!(pump(&mut app, |app| said(app, "no record of it")));
    assert!(pump(&mut app, |app| app.rows.iter().any(paused_unknown)));
    assert!(
        said(&app, "the delivery ended without an answer"),
        "{:?}",
        app.notices
    );
    assert!(!sent(&app));
    assert!(admission_free(&root), "a dead thread let the lock go");
    let _record = kept_item(&dir, b"@lead doomed");
}

/// The seat of the newest line on its way decides whether the seat that answered last keeps the
/// next one. A landed line names no seat until the lane shows its ask. RED on `a620a86d2`. Kills:
/// a line on its way that nobody reads, the oldest one, a landed one, an own notice as a row.
#[test]
fn a_line_on_its_way_decides_by_its_seat_until_the_lane_shows_its_ask() {
    let root = Root::new("flight-route");
    let (mut app, _reader) = housed(&root);
    served(&root);
    let at = writing(&mut app);
    let gate = hold(&mut app, Some(root.0.join("sessions").join("api")), "");
    spec::fleet(&mut app, 15, [spec::BUSY, spec::IDLE]);
    spec::land(&mut app, 1, spec::lane(spec::LEAD, Vec::new()));
    app.notice("api", "a notice of the app".to_owned());
    entered(&mut app, "@lead one", at);
    assert!(app.deliver());
    assert_eq!(spec::sent(&app), TO_LEAD, "one is on its way");
    let id = gate.entered.recv_timeout(PROMPT).expect("one began");
    gate.release.send(()).unwrap();
    assert!(pump(&mut app, sent), "one lands");
    assert_eq!(spec::sent(&app), LEAD_BUSY, "the lane has no such ask");
    let shown = format!("{}, 11 me ask {id} lead, 12 lead reply {id} me", spec::LEAD);
    spec::land(&mut app, 2, spec::lane(&shown, Vec::new()));
    assert_eq!(spec::sent(&app), TO_LEAD, "one is answered");
    for (line, want) in [("@colead two", LEAD_BUSY), ("@lead three", TO_LEAD)] {
        entered(&mut app, line, at);
        assert!(app.deliver());
        assert_eq!(spec::sent(&app), want, "{line}");
        gate.release.send(()).unwrap();
    }
    let drained = pump(&mut app, |app| app.sends.is_empty());
    assert!(drained, "two and three land");
}
