//! Frozen bridgeguard acceptance: the Telegram bridge itself tells the owner, once, when the
//! orchestrator is silent.
//!
//! Oracle: rulings G1 to G9 and "Rulings 2" of 26 Dec 2026 (first increment: G1, G2, G3) and the
//! lead's ruling that a gap between two bridge processes is no awake time. Never the code.
//!
//! Every time is injected: `(wall epoch seconds, boot epoch, awake seconds of this process)`. The
//! role census, the journal reader, the settings reader and the Telegram client are the real ones;
//! Telegram is the loopback server. One tick is one minute, as in production. A deadline of ten
//! awake minutes is absent at the ninth tick and present at the tenth; one of thirty is absent at
//! the twenty-ninth and present at the thirtieth.
//!
//! The pump with a listing that hangs is `bridgeguard_pump_spec.rs`; the watchdog's stamp is
//! `bridgeguard_scan_spec.rs`.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real scratch files; the boundary is about PRODUCT code"
)]

use super::{Guard, book};
use crate::json::Value;
use crate::requests::Status;
use crate::telegram::bridge::{Machine, Paths};
use crate::telegram::inbound::{
    Accepted, Chat, Inbox, Knobs, Origin, Policy, Recover, Restart, Restarted, Submit, Submitted,
    load_offset,
};
use crate::telegram::routing::{RunningSession, Seat, Target, World};
use crate::telegram::tests::{CHAT, FAKE_TOKEN, Fake, Reply};
use crate::telegram::{Api, parse_blocked, render_blocked};
use crate::time::Timestamp;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const ZERO: i64 = 1_766_700_000;
const BOOT: i64 = ZERO - 86_400;
const HOUR: i64 = 3_600;
const NIGHT: i64 = 8 * HOUR;
const UUID: &str = "01950000-0000-7000-8000-0000000000a1";
const OTHER_UUID: &str = "01950000-0000-7000-8000-0000000000b2";
const SEAT: &str = "orchestrator";
const ASK: &str = "ae-20261226T080000Z-0000a5c1";
const SECOND_ASK: &str = "ae-20261226T080100Z-0000a5c2";
const ASK_TEXT: &str = "is wanted-project shipped";
const PROJECT: &str = "wanted-project";
const STATE_FILE: &str = "bridgeguard.json";

/// What one row of a table does to the rig, to the evidence of an ask or to the state file.
type Act = fn(&Rig);
type Loss = fn(&mut Rig);
type Damage = fn(&Path);

/// A new private directory in the lane's own `TMUX_TMPDIR`, as `quietwd_spec`'s rig makes it. The
/// lane sweep removes it when a killed test could not, and an existing directory is never taken.
fn lane_root(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let lane = std::env::var_os("TMUX_TMPDIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .expect("run the bridgeguard acceptance through the test lane");
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = lane.join(format!("bg-{}-{next}-{tag}", std::process::id()));
    std::fs::create_dir(&root).expect("exclusive fixture directory");
    root
}

/// The real census over the scratch root. A tick that asks for the running sessions asks tmux, and
/// a tmux that never answers would silence the guard.
struct SeatOnly(Machine);

impl World for SeatOnly {
    fn running(&self) -> Vec<RunningSession> {
        panic!("the guard asked for the running sessions, which waits for tmux");
    }

    fn seat(&self) -> Seat {
        self.0.seat()
    }
}

/// One machine: a state root with an orchestrator seat, the bridge's guard and the clocks.
struct Rig {
    root: PathBuf,
    fake: Fake,
    api: Api,
    guard: Guard,
    wall: i64,
    boot: i64,
    awake: i64,
    launch: String,
    /// The conversation that the watchdog scans.
    uuid: &'static str,
    /// The watchdog completes a scan of the main seat every minute.
    scanning: bool,
}

impl Rig {
    /// An armed guard: the seat is launched and supervised, no scan has happened yet, and the
    /// first tick has taken its base.
    fn armed(tag: &str) -> Self {
        let mut rig = Self::launched(tag);
        rig.tick();
        assert_eq!(rig.sent(), Vec::<String>::new(), "a launch is no incident");
        rig
    }

    /// The same machine with a watchdog that scans every minute.
    fn healthy(tag: &str) -> Self {
        let mut rig = Self::launched(tag);
        rig.scanning = true;
        rig.scan();
        rig.tick();
        rig
    }

    fn launched(tag: &str) -> Self {
        let root = lane_root(tag);
        std::fs::create_dir_all(root.join("sessions").join(SEAT)).unwrap();
        std::fs::create_dir_all(root.join("telegram")).unwrap();
        let token = root.join("token");
        std::fs::write(&token, FAKE_TOKEN).unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        let fake = Fake::start(vec![Reply::ok()]);
        let api = fake.api();
        let rig = Self {
            root,
            fake,
            api,
            guard: Guard::default(),
            wall: ZERO,
            boot: BOOT,
            awake: 0,
            launch: "launch-1".to_owned(),
            uuid: UUID,
            scanning: false,
        };
        rig.configure(CHAT);
        rig.meta("");
        rig.started("human", "start:1");
        rig
    }

    // ─── the machine ─────────────────────────────────────────────────────

    fn paths(&self) -> Paths {
        Paths::under(&self.root)
    }

    fn dir(&self) -> PathBuf {
        self.root.join("sessions").join(SEAT)
    }

    fn file(&self) -> PathBuf {
        self.paths().state().join(STATE_FILE)
    }

    fn configure(&self, chat: &str) {
        self.configure_with(chat, "");
    }

    fn configure_with(&self, chat: &str, more: &str) {
        std::fs::write(
            self.root.join("config"),
            format!(
                "[telegram]\nenabled = true\ntoken_file = \"{}\"\nchat_id = \"{chat}\"\n{more}",
                self.root.join("token").display()
            ),
        )
        .unwrap();
    }

    /// The seat's record, with the launch of now and the extra rows `more`.
    fn meta(&self, more: &str) {
        self.meta_as(SEAT, UUID, more);
    }

    fn meta_as(&self, name: &str, uuid: &str, more: &str) {
        let dir = self.root.join("sessions").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession={name}\nsession_id={uuid}\nseat.main=lead\nprofile.main=claude\n\
                 agent_bin.main=claude\nlaunch_id.main={}\nmeta_agent=true\n\
                 local_config={}/orchestrator.config\ntmux_server_kind=socket\n\
                 tmux_server={}/no.sock\n{more}",
                self.launch,
                self.root.display(),
                self.root.display(),
            ),
        )
        .unwrap();
    }

    fn journal(&self, line: &str) {
        crate::events::Event::parse_line(line).expect("fixture: a readable journal row");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir().join(crate::store::EVENTS))
            .unwrap();
        std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes()).unwrap();
    }

    /// One journal row of now that is addressed to the seat; `more` is the rest of its members.
    fn row(&self, actor: &str, action: &str, reference: &str, more: &str) {
        self.journal(&format!(
            r#"{{"ts":"{}","actor":"{actor}","action":"{action}","target":"{SEAT}","ref":"{reference}","target_session":"{SEAT}","target_session_id":"{UUID}"{more}}}"#,
            Timestamp::from_epoch(self.wall)
        ));
    }

    /// One journal row of now that the main seat wrote.
    fn spoke(&self, action: &str, reference: &str, more: &str) {
        self.journal(&format!(
            r#"{{"ts":"{}","actor":"lead","action":"{action}","ref":"{reference}","actor_slot":"main","actor_session":"{SEAT}","actor_session_id":"{UUID}"{more}}}"#,
            Timestamp::from_epoch(self.wall)
        ));
    }

    fn started(&self, actor: &str, reference: &str) {
        self.row(actor, "session-start", reference, "");
    }

    fn stopped(&self, actor: &str, reference: &str, result: &str) {
        self.row(actor, crate::lifecycle::STOP_REQUEST_ACTION, reference, "");
        self.row(
            actor,
            crate::lifecycle::STOP_RESULT_ACTION,
            reference,
            &format!(r#","summary":"{result}""#),
        );
    }

    /// The watchdog of a peer stops the hung seat for a restart, and the start fails.
    fn failed_restart(&self, reference: &str) {
        self.row("watchdog", "orchestrator-restart", reference, "");
        self.stopped("watchdog", reference, crate::lifecycle::STOPPED_SUMMARY);
        self.row(
            "watchdog",
            "orchestrator-restart-result",
            reference,
            r#","summary":"The tool was gone. ae: restart FAILED — the orchestrator is stopped. A second call can start it at once. The start failed because the profile is gone.""#,
        );
    }

    fn scan_as(&self, uuid: &str, launch: &str, at: i64) {
        crate::watchdog_state::record_scan(&self.dir(), uuid, launch, at).unwrap();
    }

    fn scan(&self) {
        self.scan_as(self.uuid, &self.launch, self.wall);
    }

    // ─── the owner's ask ─────────────────────────────────────────────────

    /// The bridge carried `id` from the owner: booked, and journaled as the console journals it.
    fn asked(&self, id: &str) {
        self.booked(id);
        self.ask_row(id);
    }

    fn booked(&self, id: &str) {
        book(
            &self.paths().state(),
            UUID,
            id,
            (self.wall, self.boot, self.awake),
        )
        .unwrap();
    }

    /// A directory stands where the guard keeps its file, so no ask can be booked.
    fn blocks_bookings(&self) {
        let _ = std::fs::remove_file(self.file());
        std::fs::create_dir(self.file()).unwrap();
    }

    fn ask_row(&self, id: &str) {
        self.journal(&format!(
            r#"{{"ts":"{}","actor":"console:local","action":"ask","target":"lead","ref":"{id}","actor_session":"{SEAT}","target_slot":"main","target_session":"{SEAT}","target_session_id":"{UUID}","summary":"{ASK_TEXT}"}}"#,
            Timestamp::from_epoch(self.wall)
        ));
    }

    /// The owner takes `id` back at the console, whose row names no route.
    fn withdrawn(&self, id: &str) {
        self.journal(&format!(
            r#"{{"ts":"{}","actor":"console:local","action":"cancel","target":"lead","ref":"{id}","summary":"withdrawn"}}"#,
            Timestamp::from_epoch(self.wall)
        ));
    }

    fn replied(&self, id: &str) {
        self.spoke(
            "reply",
            id,
            r#","target":"console:local","summary":"yes it is""#,
        );
    }

    /// What the present request join says of `id`: a fixture row that the join does not read would
    /// prove nothing.
    fn status(&self, id: &str) -> (Status, bool) {
        let bytes = std::fs::read(self.dir().join(crate::store::EVENTS)).unwrap();
        let request = crate::requests::states(&bytes)
            .into_iter()
            .find(|request| request.id == id.as_bytes())
            .expect("fixture: the ask is in the ledger");
        (request.status, request.accepted.is_some())
    }

    // ─── time ────────────────────────────────────────────────────────────

    fn tick(&mut self) {
        let world = SeatOnly(
            Machine::under(self.paths().roots()).with_census(crate::settings_menu::role_holder),
        );
        self.guard.tick(
            &self.paths(),
            &world,
            &self.api,
            (self.wall, self.boot, self.awake),
        );
    }

    /// `count` awake minutes with one tick each.
    fn minutes(&mut self, count: u32) {
        self.run(count, 60);
    }

    /// Five awake hours, in steps of five minutes to spare the disk: long enough for every
    /// suppression window that ae has elsewhere.
    fn later(&mut self) {
        self.run(60, 300);
    }

    fn run(&mut self, ticks: u32, step: i64) {
        for _ in 0..ticks {
            self.wall += step;
            self.awake += step;
            if self.scanning {
                self.scan();
            }
            self.tick();
        }
    }

    /// The machine sleeps for `secs`: the wall runs on and the monotonic clock stands still, but
    /// for the short dark wakes, in which the bridge ticks and no watchdog cycle ends.
    fn sleep(&mut self, secs: i64) {
        for _ in 0..8 {
            self.wall += secs / 8;
            self.awake += 1;
            self.tick();
        }
    }

    /// The bridge process ends and another one starts `gap` wall seconds later.
    fn restart_bridge(&mut self, gap: i64) {
        self.guard = Guard::default();
        self.wall += gap;
        self.awake = 0;
        self.tick();
    }

    fn reboot(&mut self) {
        self.boot = self.wall + 30;
        self.restart_bridge(60);
    }

    // ─── the phone ───────────────────────────────────────────────────────

    /// Every text that reached the service, accepted or refused.
    fn sent(&self) -> Vec<String> {
        self.fake
            .requests()
            .iter()
            .filter(|seen| seen.path.ends_with("/sendMessage"))
            .map(|seen| crate::json::parse(&seen.body).expect("a JSON body"))
            .map(|body| body.get_str("text").unwrap_or_default().to_owned())
            .collect()
    }

    /// The chat that each of them named.
    fn chats(&self) -> Vec<String> {
        self.fake
            .requests()
            .iter()
            .filter(|seen| seen.path.ends_with("/sendMessage"))
            .map(|seen| crate::json::parse(&seen.body).expect("a JSON body"))
            .map(|body| match body.get("chat_id") {
                Some(Value::Num(id)) => id.to_string(),
                Some(Value::Str(id)) => id.clone(),
                other => panic!("a chat id: {other:?}"),
            })
            .collect()
    }

    /// Nothing after `quiet` minutes, exactly one notice after `by` minutes, and no second one in
    /// the hours after it.
    fn told_once_between(&mut self, quiet: u32, by: u32) -> String {
        let before = self.sent().len();
        self.minutes(quiet);
        assert_eq!(
            self.sent().len(),
            before,
            "{quiet} awake minutes are inside the deadline: {:?}",
            self.sent()
        );
        self.minutes(by - quiet);
        assert_eq!(
            self.sent().len(),
            before + 1,
            "one notice by {by} awake minutes: {:?}",
            self.sent()
        );
        self.later();
        let sent = self.sent();
        assert_eq!(
            sent.len(),
            before + 1,
            "one incident, one message: {sent:?}"
        );
        let text = sent[before].clone();
        self.is_clean(&text);
        text
    }

    /// No path, no identity, no project and none of the owner's words. It names what is silent and
    /// a time.
    fn is_clean(&self, text: &str) {
        self.leaks_nothing(text);
        assert!(text.to_lowercase().contains("orchestrator"), "{text}");
    }

    fn leaks_nothing(&self, text: &str) {
        let root = self.root.display().to_string();
        for leak in [root.as_str(), "/sessions/", UUID, PROJECT, FAKE_TOKEN] {
            assert!(!text.contains(leak), "the notice shows {leak:?}: {text}");
        }
    }

    fn quiet_for(&mut self, minutes: u32, why: &str) {
        let before = self.sent().len();
        self.minutes(minutes);
        assert_eq!(self.sent().len(), before, "{why}: {:?}", self.sent());
    }

    fn quiet_later(&mut self, why: &str) {
        let before = self.sent().len();
        self.later();
        assert_eq!(self.sent().len(), before, "{why}: {:?}", self.sent());
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn says_one_of(text: &str, what: &str, words: &[&str]) {
    let lower = text.to_lowercase();
    assert!(
        words.iter().any(|word| lower.contains(word)),
        "the notice does not say {what}, as one of {words:?}: {text}"
    );
}

/// A time of day as `HH:MM`, or a duration as a number before `min`.
fn says_since_when(text: &str) {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let clock = (0..bytes.len())
        .any(|at| digit(at) && digit(at + 1) && bytes.get(at + 2) == Some(&b':') && digit(at + 3));
    let duration = text.match_indices("min").any(|(at, _)| {
        text[..at]
            .trim_end_matches([' ', '-'])
            .ends_with(|c: char| c.is_ascii_digit())
    });
    assert!(clock || duration, "since when or for how long: {text}");
}

fn says_what_ae_does(text: &str) {
    says_one_of(
        text,
        "what ae tries by itself",
        &["by itself", "on its own", "automatic"],
    );
}

/// G5 for a seat that is gone or blind: the reason, since when, what ae tries by itself and the
/// one thing that helps. The words are alternatives, not a pinned sentence.
fn is_gone(text: &str) {
    says_one_of(
        text,
        "what is wrong",
        &[
            "cannot see",
            "not seen",
            "no sign",
            "no scan",
            "no completed scan",
            "not been scanned",
            "not been checked",
            "is stopped",
            "is down",
            "restart failed",
        ],
    );
    says_since_when(text);
    says_what_ae_does(text);
    says_one_of(text, "what helps", &["/orchestrator restart"]);
}

const ROLE: [&str; 4] = ["role", "which session", "more than one", "ambiguous"];
const RECORDS: [&str; 3] = ["record", "journal", "history"];
const LEDGER: [&str; 4] = ["record", "ledger", "bridgeguard.json", "list of open"];

/// G5b: ae cannot read what it needs, so a restart is no advice and a lead must look at it.
fn needs_a_lead(text: &str, unread: &[&str]) {
    assert!(text.contains("cannot check"), "{text}");
    says_one_of(text, "what ae cannot read", unread);
    says_one_of(text, "who must look at it", &["lead"]);
    assert!(
        !text.contains("/orchestrator restart"),
        "a restart is advice for a seat that is known: {text}"
    );
}

/// G5 for an ask without an answer. It does not call the seat dead.
fn is_unanswered(text: &str) {
    says_one_of(text, "what is wrong", &["answer", "reply", "replied"]);
    says_since_when(text);
    says_what_ae_does(text);
    says_one_of(
        text,
        "what helps",
        &[
            "ask again",
            "send it again",
            "send the message again",
            "/orchestrator restart",
        ],
    );
    let lower = text.to_lowercase();
    for claim in ["is dead", "is gone", "is stopped", "has stopped", "is down"] {
        assert!(
            !lower.contains(&format!("orchestrator {claim}")),
            "an overdue ask is no dead seat: {text}"
        );
    }
}

// ─── G1, G2: no completed scan ───────────────────────────────────────────

#[test]
fn a_supervised_seat_that_was_never_scanned_is_told_once_after_ten_awake_minutes() {
    // Arms at the launch itself: a watchdog that never came up leaves no stamp to miss.
    let mut rig = Rig::armed("never");
    let text = rig.told_once_between(9, 10);
    is_gone(&text);
}

#[test]
fn a_seat_whose_scans_end_is_told_ten_awake_minutes_after_the_last_one() {
    let mut rig = Rig::healthy("ends");
    rig.quiet_later("a seat that is scanned is healthy, however idle");
    rig.scanning = false;
    is_gone(&rig.told_once_between(9, 10));
}

#[test]
fn an_outage_after_a_recovery_is_a_new_incident() {
    let mut rig = Rig::healthy("again");
    rig.scanning = false;
    is_gone(&rig.told_once_between(9, 10));
    rig.scanning = true;
    rig.quiet_later("no message says that it is over");
    rig.scanning = false;
    is_gone(&rig.told_once_between(9, 10));
}

#[test]
fn a_healthy_fleet_without_a_promise_is_quiet_across_a_night_a_restart_and_a_reboot() {
    let mut rig = Rig::healthy("quiet");
    rig.quiet_later("hours without a promise");
    rig.sleep(NIGHT);
    rig.quiet_for(5, "the first minutes after a night");
    rig.restart_bridge(NIGHT);
    rig.quiet_for(60, "after a restart of the bridge");
    rig.reboot();
    rig.quiet_for(60, "after a reboot");
    assert_eq!(rig.sent(), Vec::<String>::new());
}

#[test]
fn a_stamp_of_another_launch_another_session_or_an_earlier_scan_renews_nothing() {
    for (tag, uuid, launch, moves) in [
        ("launch", UUID, "launch-0", true),
        ("session", OTHER_UUID, "launch-1", true),
        ("same", UUID, "launch-1", false),
    ] {
        let mut rig = Rig::armed(&format!("stale-{tag}"));
        rig.scan();
        rig.tick();
        let first = rig.wall;
        for minute in 1..=10 {
            rig.wall += 60;
            rig.awake += 60;
            rig.scan_as(uuid, launch, if moves { rig.wall } else { first });
            rig.tick();
            if minute == 9 {
                assert!(rig.sent().is_empty(), "{tag}: {:?}", rig.sent());
            }
        }
        assert_eq!(rig.sent().len(), 1, "{tag}: {:?}", rig.sent());
    }
}

#[test]
fn automatic_restarts_that_never_reach_a_scan_do_not_move_the_first_miss() {
    // A loop of restarts, each younger than ten minutes, must not hide the seat for ever.
    let mut rig = Rig::armed("loop");
    for round in 2..=3 {
        rig.quiet_for(4, "inside the deadline");
        rig.row(
            "watchdog",
            "orchestrator-restart",
            &format!("watchdog:{round}"),
            "",
        );
        rig.launch = format!("launch-{round}");
        rig.meta("");
        rig.started("watchdog", &format!("watchdog:{round}"));
    }
    is_gone(&rig.told_once_between(1, 2));
}

#[test]
fn a_night_of_sleep_is_not_counted_against_the_scans() {
    let mut rig = Rig::armed("night");
    rig.minutes(5);
    rig.sleep(NIGHT);
    is_gone(&rig.told_once_between(4, 5));
}

#[test]
fn awake_time_adds_up_across_a_restart_of_the_bridge_and_the_gap_is_not_counted() {
    // Wrong implementations caught: a timer that starts anew with each process, so a bridge that
    // restarts often never tells; and a wall-clock age, so a night tells at once.
    let mut rig = Rig::armed("adds-up");
    rig.minutes(5);
    rig.restart_bridge(NIGHT);
    is_gone(&rig.told_once_between(4, 5));
    rig.restart_bridge(NIGHT);
    rig.quiet_later("a told incident stays told in the next process");
}

#[test]
fn another_boot_counts_anew_and_is_no_recovery() {
    let mut rig = Rig::armed("boot");
    rig.minutes(8);
    rig.reboot();
    is_gone(&rig.told_once_between(9, 10));
    rig.reboot();
    rig.quiet_later("a reboot is no recovery: the told incident stands");
}

#[test]
fn a_seat_that_is_stopped_on_purpose_or_not_supervised_owes_no_scan() {
    let stops: [(&str, Act); 6] = [
        ("stop", |rig| {
            rig.stopped("human", "stop:1", crate::lifecycle::STOPPED_SUMMARY);
        }),
        ("already", |rig| {
            rig.stopped("human", "stop:1", crate::lifecycle::ALREADY_STOPPED_SUMMARY);
        }),
        ("off", |rig| rig.meta("watchdog=false\n")),
        ("zero", |rig| rig.meta("watchdog=0\n")),
        ("loop", |rig| rig.meta("loop=off\n")),
        ("ended", |rig| {
            std::fs::remove_dir_all(rig.dir()).unwrap();
        }),
    ];
    for (tag, stop) in stops {
        let mut rig = Rig::healthy(&format!("purpose-{tag}"));
        rig.minutes(5);
        rig.scanning = false;
        stop(&rig);
        rig.quiet_later(tag);
    }
}

#[test]
fn a_stop_that_failed_a_stop_of_a_restart_and_a_stop_before_the_launch_disarm_nothing() {
    let rows: [(&str, Act); 3] = [
        ("failed", |rig| {
            rig.stopped("human", "stop:1", "FAILED: the session is still there");
        }),
        ("restart", |rig| {
            rig.row("watchdog", "orchestrator-restart", "watchdog:9", "");
            rig.stopped("watchdog", "watchdog:9", crate::lifecycle::STOPPED_SUMMARY);
        }),
        ("earlier", |rig| {
            rig.stopped("human", "stop:1", crate::lifecycle::STOPPED_SUMMARY);
            rig.started("human", "start:2");
        }),
    ];
    for (tag, write) in rows {
        let mut rig = Rig::armed(&format!("armed-{tag}"));
        write(&rig);
        let text = rig.told_once_between(9, 10);
        is_gone(&text);
    }
}

#[test]
fn no_role_was_ever_configured_so_nothing_is_told() {
    let mut rig = Rig::launched("vacant");
    std::fs::remove_dir_all(rig.dir()).unwrap();
    rig.tick();
    rig.quiet_later("no orchestrator, no promise");
}

#[test]
fn a_role_that_turns_ambiguous_after_arming_gives_one_general_warning() {
    let mut rig = Rig::healthy("ambiguous");
    rig.minutes(5);
    rig.meta_as("second", OTHER_UUID, "");
    rig.minutes(12);
    let sent = rig.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].contains("ae cannot check the orchestrator"),
        "{sent:?}"
    );
    rig.is_clean(&sent[0]);
    needs_a_lead(&sent[0], &ROLE);
    rig.quiet_later("one warning for one ambiguity");
}

#[test]
fn a_silent_seat_with_an_unreadable_journal_needs_a_lead_and_no_restart() {
    let mut rig = Rig::healthy("journal");
    rig.scanning = false;
    let journal = rig.dir().join(crate::store::EVENTS);
    std::fs::remove_file(&journal).unwrap();
    std::fs::create_dir(&journal).unwrap();
    needs_a_lead(&rig.told_once_between(9, 10), &RECORDS);
}

// ─── G2: an automatic restart that failed ────────────────────────────────

#[test]
fn a_failed_automatic_restart_is_told_at_once_and_counts_as_one_incident() {
    let mut rig = Rig::healthy("failed");
    rig.minutes(5);
    rig.scanning = false;
    // The restart comes after the last scan, not in the same second.
    rig.wall += 20;
    rig.awake += 20;
    rig.failed_restart("watchdog:1");
    is_gone(&rig.told_once_between(0, 2));
    rig.failed_restart("watchdog:2");
    rig.quiet_later("the next attempt fails for the same incident");
}

#[test]
fn a_refused_attempt_on_a_seat_that_is_scanned_is_no_failed_restart() {
    // The empty outcome alone also covers attempts that ae refused.
    let mut rig = Rig::healthy("refused");
    rig.row("watchdog", "orchestrator-restart", "watchdog:1", "");
    rig.row(
        "watchdog",
        "orchestrator-restart-result",
        "watchdog:1",
        r#","summary":"The seat was silent. ae: the orchestrator already runs.""#,
    );
    rig.quiet_later("the seat runs and is scanned");
}

#[test]
fn a_new_scan_ends_an_earlier_failed_restart() {
    let mut rig = Rig::healthy("ended");
    rig.minutes(5);
    rig.failed_restart("watchdog:1");
    rig.launch = "launch-2".to_owned();
    rig.meta("");
    rig.started("human", "start:2");
    rig.quiet_later("the seat came back before the next tick");
}

#[test]
fn a_failed_restart_from_before_the_last_start_or_stop_gives_no_alarm() {
    // G2d. No scan has happened since, so only the later row can end the failure.
    let later: [(&str, bool, Act); 3] = [
        ("start", true, |rig| rig.started("human", "start:2")),
        ("stop-start", true, |rig| {
            rig.stopped("human", "stop:1", crate::lifecycle::STOPPED_SUMMARY);
            rig.started("human", "start:2");
        }),
        ("stop", false, |rig| {
            rig.stopped("human", "stop:1", crate::lifecycle::ALREADY_STOPPED_SUMMARY);
        }),
    ];
    for (tag, runs, write) in later {
        let mut rig = Rig::armed(&format!("before-{tag}"));
        rig.failed_restart("watchdog:1");
        rig.wall += 20;
        if runs {
            rig.launch = "launch-2".to_owned();
            rig.meta("");
        }
        write(&rig);
        if runs {
            let text = rig.told_once_between(9, 10);
            is_gone(&text);
            assert!(
                !text.to_lowercase().contains("restart failed"),
                "{tag}: the present launch did not fail: {text}"
            );
        } else {
            rig.quiet_later("the seat is stopped on purpose");
        }
    }
}

// ─── G3: no answer ───────────────────────────────────────────────────────

#[test]
fn an_ask_without_an_answer_is_told_once_after_thirty_awake_minutes() {
    let mut rig = Rig::healthy("ask");
    rig.asked(ASK);
    rig.minutes(10);
    // Other activity of the seat never counts as an answer.
    rig.spoke("state", "working", "");
    rig.spoke("memo", "topic", r#","summary":"still at it""#);
    rig.ask_row(SECOND_ASK);
    rig.replied(SECOND_ASK);
    assert_eq!(rig.status(ASK), (Status::Pending, false));
    assert_eq!(rig.status(SECOND_ASK).0, Status::Replied);
    is_unanswered(&rig.told_once_between(19, 20));
    rig.replied(ASK);
    rig.quiet_later("no message says that it is over");
}

#[test]
fn a_reply_or_a_withdrawal_in_time_owes_the_owner_nothing() {
    let mut rig = Rig::healthy("answered");
    rig.asked(ASK);
    rig.asked(SECOND_ASK);
    rig.minutes(29);
    rig.replied(ASK);
    rig.withdrawn(SECOND_ASK);
    assert_eq!(rig.status(ASK).0, Status::Replied);
    assert_eq!(rig.status(SECOND_ASK).0, Status::Cancelled);
    rig.quiet_later("both promises are kept");
}

#[test]
fn an_accepted_ask_stays_open_and_is_told_once_as_accepted() {
    let mut rig = Rig::healthy("accepted");
    rig.asked(ASK);
    rig.minutes(3);
    rig.spoke(
        "accept",
        ASK,
        r#","target":"console:local","summary":"I look at it""#,
    );
    assert_eq!(rig.status(ASK), (Status::Pending, true));
    let text = rig.told_once_between(26, 27);
    is_unanswered(&text);
    assert!(text.to_lowercase().contains("accepted"), "{text}");
}

#[test]
fn a_replayed_ask_keeps_the_deadline_of_its_first_submission() {
    let mut rig = Rig::healthy("replay");
    rig.asked(ASK);
    rig.minutes(20);
    rig.booked(ASK);
    is_unanswered(&rig.told_once_between(9, 10));
    rig.booked(ASK);
    rig.quiet_later("a replay after the notice opens no second incident");
}

#[test]
fn a_pending_ask_keeps_its_deadline_across_a_night_and_a_restart_of_the_bridge() {
    let mut rig = Rig::healthy("ask-night");
    rig.asked(ASK);
    rig.minutes(15);
    rig.sleep(NIGHT);
    rig.minutes(5);
    rig.restart_bridge(NIGHT);
    rig.minutes(5);
    rig.sleep(NIGHT);
    // Twenty-five awake minutes so far, in two processes and three days of wall time.
    is_unanswered(&rig.told_once_between(4, 5));
}

#[test]
fn an_ask_stays_owed_when_the_seat_is_stopped_on_purpose() {
    // The stop ends the promise of scans only.
    let mut rig = Rig::healthy("ask-stopped");
    rig.asked(ASK);
    rig.minutes(5);
    rig.scanning = false;
    rig.stopped("human", "stop:1", crate::lifecycle::STOPPED_SUMMARY);
    let text = rig.told_once_between(24, 25);
    says_one_of(&text, "what is wrong", &["answer", "reply", "replied"]);
}

#[test]
fn an_ask_whose_evidence_is_lost_is_told_once_as_cannot_check() {
    // An ask that was seen pending is not answered because its journal is gone.
    let losses: [(&str, bool, Loss); 4] = [
        // The submission was uncertain and its opening never reached the journal.
        ("no-opening", false, |_| {}),
        ("no-journal", true, |rig| {
            std::fs::remove_file(rig.dir().join(crate::store::EVENTS)).unwrap();
        }),
        ("unreadable", true, |rig| {
            let journal = rig.dir().join(crate::store::EVENTS);
            std::fs::remove_file(&journal).unwrap();
            std::fs::create_dir(&journal).unwrap();
        }),
        // Another conversation holds the seat now. Its journal proves nothing about the first.
        ("other-seat", true, |rig| {
            rig.uuid = OTHER_UUID;
            rig.meta_as(SEAT, OTHER_UUID, "");
            std::fs::remove_file(rig.dir().join(crate::store::EVENTS)).unwrap();
        }),
    ];
    for (tag, opened, lose) in losses {
        // The seat is scanned all the time, so only the ask may speak.
        let mut rig = Rig::healthy(&format!("lost-{tag}"));
        if opened {
            rig.asked(ASK);
            assert_eq!(rig.status(ASK), (Status::Pending, false));
        } else {
            rig.booked(ASK);
        }
        rig.minutes(5);
        lose(&mut rig);
        rig.minutes(25);
        rig.later();
        let sent = rig.sent();
        assert_eq!(sent.len(), 1, "{tag}: one warning: {sent:?}");
        assert!(sent[0].contains("cannot check"), "{tag}: {sent:?}");
        assert!(
            !sent[0].contains("/orchestrator restart"),
            "{tag}: the seat is scanned, so a restart is no advice: {sent:?}"
        );
        for sentence in sent[0].to_lowercase().split(['.', ';', '\n']) {
            let claims = [
                "was answered",
                "is answered",
                "been answered",
                "has answered",
            ]
            .iter()
            .any(|claim| sentence.contains(claim));
            assert!(
                !claims || sentence.contains("cannot check"),
                "{tag}: lost evidence is never an answer: {sent:?}"
            );
        }
        rig.is_clean(&sent[0]);
    }
}

#[test]
fn two_open_asks_keep_their_own_deadlines() {
    // Wrong implementations caught: one slot for the ask, and an answer that ends every ask.
    let mut rig = Rig::healthy("two-asks");
    rig.asked(ASK);
    rig.minutes(10);
    rig.asked(SECOND_ASK);
    rig.quiet_for(19, "both are inside their deadlines");
    rig.minutes(1);
    assert_eq!(rig.sent().len(), 1, "the first ask: {:?}", rig.sent());
    rig.replied(ASK);
    assert_eq!(rig.status(ASK).0, Status::Replied);
    assert_eq!(rig.status(SECOND_ASK), (Status::Pending, false));
    is_unanswered(&rig.told_once_between(9, 10));
}

#[test]
fn an_ask_the_bridge_did_not_carry_is_none_of_its_business() {
    let mut rig = Rig::healthy("foreign");
    rig.ask_row(ASK);
    rig.quiet_later("the owner asked at the keyboard");
}

#[test]
fn a_dead_seat_and_an_overdue_ask_are_two_reasons_and_no_more() {
    let mut rig = Rig::armed("both");
    rig.asked(ASK);
    rig.minutes(10);
    assert_eq!(rig.sent().len(), 1, "{:?}", rig.sent());
    rig.minutes(20);
    assert_eq!(rig.sent().len(), 2, "{:?}", rig.sent());
    rig.quiet_later("two reasons, two messages");
}

// ─── G3a: the inbound side books before it checkpoints ───────────────────

type Outcome = fn(String) -> Submitted;

/// The real inbound poll with a submitter that journals the ask as the console does.
struct Phone<'a> {
    rig: &'a Rig,
    outcome: Mutex<Vec<Outcome>>,
    asked: Mutex<Vec<String>>,
    /// Every submission in order, the replays included.
    calls: Mutex<Vec<String>>,
    /// Telegram takes no notice that ae cannot watch for an answer.
    refuses: bool,
    /// Every such notice that it took.
    heard: Mutex<Vec<String>>,
}

impl<'a> Phone<'a> {
    fn new(rig: &'a Rig, outcome: Vec<Outcome>) -> Self {
        Self {
            rig,
            outcome: Mutex::new(outcome),
            asked: Mutex::default(),
            calls: Mutex::default(),
            refuses: false,
            heard: Mutex::default(),
        }
    }
}

impl Phone<'_> {
    /// How often each message was submitted, in the order of the first submissions.
    fn submissions(&self) -> Vec<usize> {
        let calls = self.calls.lock().unwrap();
        let asked = self.asked.lock().unwrap();
        asked
            .iter()
            .map(|id| calls.iter().filter(|call| *call == id).count())
            .collect()
    }

    /// Every notice that the owner has by now, through the chat or through the shared `Api`.
    fn notices(&self) -> Vec<String> {
        let mut all = self.heard.lock().unwrap().clone();
        if !self.refuses {
            all.extend(self.rig.sent());
        }
        all
    }
}

/// A notice about the owner's own ask, not the general one about a file or a role.
fn is_about_the_ask(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["your message", "your question", "your ask"]
        .iter()
        .any(|word| lower.contains(word))
}

/// G3b: the message of the owner arrived, and ae cannot watch for its answer.
fn is_unwatched(text: &str) -> bool {
    text.contains("cannot watch") || text.contains("cannot check")
}

impl Submit for Phone<'_> {
    fn submit(&self, _: &Target, _: &str, origin: &Origin) -> Submitted {
        let id = origin.request_id();
        self.calls.lock().unwrap().push(id.clone());
        let mut asked = self.asked.lock().unwrap();
        if !asked.contains(&id) {
            self.rig.ask_row(&id);
            asked.push(id.clone());
        }
        let mut outcomes = self.outcome.lock().unwrap();
        let outcome = if outcomes.len() > 1 {
            outcomes.remove(0)
        } else {
            outcomes[0]
        };
        outcome(id)
    }
}

impl Chat for Phone<'_> {
    fn say(&self, text: &str) {
        let _ = self.say_confirmed(text);
    }

    fn say_confirmed(&self, text: &str) -> Accepted {
        if is_unwatched(text) {
            if self.refuses {
                return Accepted::No;
            }
            self.heard.lock().unwrap().push(text.to_owned());
        }
        Accepted::Yes
    }
}

/// The two running sessions the message can go to, and the proven seat.
struct Fleet {
    root: PathBuf,
}

impl World for Fleet {
    fn running(&self) -> Vec<RunningSession> {
        [(SEAT, UUID, true), ("work", OTHER_UUID, false)]
            .map(|(name, uuid, meta_agent)| RunningSession {
                name: name.to_owned(),
                dir: self.root.join("sessions").join(name),
                session_id: uuid.to_owned(),
                meta_agent,
                main: Some("claude:lead".to_owned()),
                agents: vec!["claude:lead".to_owned()],
                pair: vec!["lead".to_owned()],
                last_active: None,
            })
            .to_vec()
    }

    fn seat(&self) -> Seat {
        Seat::Held {
            name: SEAT.to_owned(),
            dir: self.root.join("sessions").join(SEAT),
        }
    }
}

fn sent(id: String) -> Submitted {
    Submitted::Sent {
        id,
        seat: "lead".to_owned(),
        note: None,
    }
}

fn unconfirmed(id: String) -> Submitted {
    Submitted::Unconfirmed {
        id,
        seat: "lead".to_owned(),
    }
}

fn replayed(id: String) -> Submitted {
    Submitted::Replayed {
        id,
        seat: "lead".to_owned(),
    }
}

/// One poll of a new bridge that fetches the owner's message `text` as update 5; the offset after.
fn poll(rig: &Rig, phone: &Phone<'_>, text: &str) -> i64 {
    let mut inbox = Inbox::new(rig.paths().state(), Knobs::default());
    poll_all(rig, &mut inbox, phone, &[(5, text)])
}

/// One poll of `inbox` that fetches the `owed` updates behind the stored offset; the offset after.
/// The inbox and the guard share the one `Api`, as in the running bridge (G3c).
fn poll_all(rig: &Rig, inbox: &mut Inbox, phone: &Phone<'_>, owed: &[(i64, &str)]) -> i64 {
    let stored = load_offset(&inbox.offset_path()).unwrap();
    let updates: Vec<String> = owed
        .iter()
        .filter(|(id, _)| *id > stored)
        .map(|(id, text)| {
            format!(
                r#"{{"update_id":{id},"message":{{"message_id":{id},"text":"{text}","date":{},"from":{{"id":42}},"chat":{{"id":{CHAT},"type":"private"}}}}}}"#,
                rig.wall
            )
        })
        .collect();
    let body = format!(r#"{{"ok":true,"result":[{}]}}"#, updates.join(","));
    // The answer to the fetch, then the one to each message that the inbox sends itself.
    let taken = if phone.refuses {
        Reply::json(500, r#"{"ok":false,"description":"no"}"#)
    } else {
        Reply::ok()
    };
    rig.fake.script(vec![Reply::json(200, &body), taken]);
    let _ = inbox.poll(
        &rig.api,
        &Policy::new(CHAT, vec!["42".to_owned()]),
        &Fleet {
            root: rig.root.clone(),
        },
        phone,
        phone,
        rig.wall,
    );
    rig.fake.script(vec![Reply::ok()]);
    load_offset(&inbox.offset_path()).unwrap()
}

/// An ask to the seat, a message to a project and the restart order, in one batch.
const QUEUE: [(i64, &str); 3] = [
    (5, ASK_TEXT),
    (6, "@work:lead go on"),
    (7, "/orchestrator restart"),
];

/// The restart orders that the bridge carried out.
#[derive(Debug, Default)]
struct Restarts(Mutex<Vec<String>>);

impl Recover for Restarts {
    fn restart(&self, order: &Restart) -> Restarted {
        self.0.lock().unwrap().push(order.input_id.clone());
        Restarted {
            done: true,
            text: "runs again".to_owned(),
        }
    }
}

#[test]
fn every_submission_to_the_seat_is_booked_by_the_real_inbound_poll() {
    // Sent, also an uncertain one, and the replay of one whose booking a crash cut off.
    let outcomes: [(&str, Outcome); 3] = [
        ("sent", sent),
        ("unconfirmed", unconfirmed),
        ("replayed", replayed),
    ];
    for (tag, outcome) in outcomes {
        let mut rig = Rig::healthy(&format!("inbound-{tag}"));
        let phone = Phone::new(&rig, vec![outcome]);
        assert_eq!(poll(&rig, &phone, "status please"), 5, "{tag}");
        let asked = phone.asked.into_inner().unwrap();
        assert_eq!(asked.len(), 1, "fixture: the message reached the submitter");
        assert_eq!(rig.status(&asked[0]), (Status::Pending, false));
        // The poll books with the clocks of this process, not with the injected ones, so only the
        // upper bound of a deadline that starts anew is pinned here.
        rig.quiet_for(25, tag);
        rig.minutes(40);
        let told = rig.sent();
        assert_eq!(told.len(), 1, "{tag}: {told:?}");
        is_unanswered(&told[0]);
    }
}

#[test]
fn a_booking_that_cannot_be_written_holds_the_offset_and_the_replay_books_it() {
    let mut rig = Rig::healthy("inbound-held");
    let _ = std::fs::remove_file(rig.file());
    std::fs::create_dir(rig.file()).unwrap();
    let phone = Phone::new(&rig, vec![sent as Outcome, replayed]);
    assert!(
        poll(&rig, &phone, "status please") < 5,
        "the update is checkpointed although its ask is booked nowhere"
    );
    std::fs::remove_dir(rig.file()).unwrap();
    assert_eq!(poll(&rig, &phone, "status please"), 5);
    rig.restart_bridge(5);
    rig.minutes(65);
    let told = rig.sent();
    assert_eq!(told.len(), 1, "the replay booked the ask: {told:?}");
    is_unanswered(&told[0]);
}

#[test]
fn an_ask_to_another_session_is_not_booked_and_never_waits_for_the_guard() {
    let mut rig = Rig::healthy("inbound-other");
    let _ = std::fs::remove_file(rig.file());
    std::fs::create_dir(rig.file()).unwrap();
    let phone = Phone::new(&rig, vec![sent as Outcome]);
    assert_eq!(
        poll(&rig, &phone, "@work:lead status please"),
        5,
        "an ask to a project does not hang on the guard's file"
    );
    assert_eq!(phone.asked.into_inner().unwrap().len(), 1);
    std::fs::remove_dir(rig.file()).unwrap();
    rig.restart_bridge(60);
    rig.quiet_for(65, "the ask went to another session");
}

#[test]
fn an_ask_that_cannot_be_booked_never_holds_the_queue_of_the_owner() {
    // G3b. The queue goes on after the present bound of retries, also when Telegram refuses the
    // notice, and the same running bridge then tells it outside the queue (G3c).
    for (tag, refuses) in [("told", false), ("untold", true)] {
        let mut rig = Rig::healthy(&format!("queue-{tag}"));
        rig.blocks_bookings();
        let restarts = Arc::new(Restarts::default());
        let mut inbox =
            Inbox::new(rig.paths().state(), Knobs::default()).with_recovery(restarts.clone());
        let mut phone = Phone::new(&rig, vec![sent as Outcome, replayed]);
        phone.refuses = refuses;
        let bound = Knobs::default().retry_max;
        for poll in 1..bound {
            let offset = poll_all(&rig, &mut inbox, &phone, &QUEUE);
            assert!(offset < 5, "{tag}: poll {poll} gave the ask up: {offset}");
            assert_eq!(phone.notices(), Vec::<String>::new(), "{tag}: poll {poll}");
            assert_eq!(
                restarts.0.lock().unwrap().len(),
                1,
                "{tag}: the restart order waits for no retry of the ask"
            );
        }
        let offset = poll_all(&rig, &mut inbox, &phone, &QUEUE);
        assert_eq!(offset, 7, "{tag}: the queue stands behind an unbooked ask");
        assert_eq!(restarts.0.lock().unwrap().len(), 1, "{tag}: ordered once");
        let submissions = phone.submissions();
        assert_eq!(submissions.len(), 2, "{tag}: both arrived");
        assert!(submissions[0] <= bound as usize, "{tag}: {submissions:?}");
        assert_eq!(submissions[1], 1, "{tag}: the project has it once");
        let mut told = phone.notices();
        assert_eq!(told.len(), usize::from(!refuses), "{tag}: {told:?}");
        let mut tried = rig.sent().len();

        // The file stays unusable. Its own notice is due after thirty minutes, not before.
        rig.minutes(20);
        told.extend(rig.sent().split_off(tried));
        tried = rig.sent().len();
        assert_eq!(told.len(), 1, "{tag}: told once: {told:?}");
        let notice = told[0].clone();
        assert!(is_unwatched(&notice), "{tag}: {notice}");
        assert!(is_about_the_ask(&notice), "{tag}: {notice}");
        assert!(!notice.contains(ASK_TEXT), "{tag}: {notice}");
        rig.leaks_nothing(&notice);
        rig.later();
        let rest = rig.sent().split_off(tried);
        assert!(rest.len() <= 1, "{tag}: at most the file's own: {rest:?}");
        assert!(!rest.contains(&notice), "{tag}: told twice: {rest:?}");
    }
}

#[test]
fn a_damaged_guard_file_that_can_be_written_holds_no_queue_either() {
    // G3c lets the guard set the damaged file aside. Then the ask is booked, and its own notice is
    // due after thirty minutes. Without that, the ask is told as unwatched. Both are right.
    let mut rig = Rig::healthy("queue-cut");
    std::fs::write(rig.file(), "[{\"session_id\":").unwrap();
    let restarts = Arc::new(Restarts::default());
    let mut inbox =
        Inbox::new(rig.paths().state(), Knobs::default()).with_recovery(restarts.clone());
    let phone = Phone::new(&rig, vec![sent as Outcome, replayed]);
    let mut offset = poll_all(&rig, &mut inbox, &phone, &QUEUE);
    assert_eq!(restarts.0.lock().unwrap().len(), 1, "restarted at once");
    for _ in 1..Knobs::default().retry_max {
        offset = poll_all(&rig, &mut inbox, &phone, &QUEUE);
    }
    assert_eq!(offset, 7, "the queue stands behind a damaged file");
    assert_eq!(phone.submissions().len(), 2, "both arrived");
    assert_eq!(phone.submissions()[1], 1, "the project has it once");
    assert_eq!(restarts.0.lock().unwrap().len(), 1, "ordered once");
    let mut told = phone.heard.into_inner().unwrap();
    rig.minutes(65);
    rig.later();
    told.extend(rig.sent());
    let (ask, file): (Vec<String>, Vec<String>) =
        told.into_iter().partition(|text| is_about_the_ask(text));
    assert_eq!(ask.len(), 1, "the ask is not dropped: {ask:?}");
    if !is_unwatched(&ask[0]) {
        is_unanswered(&ask[0]);
    }
    assert_eq!(file.len(), 1, "the damage is told once: {file:?}");
    needs_a_lead(&file[0], &LEDGER);
}

#[test]
fn a_second_ask_behind_an_unbooked_one_arrives_as_well() {
    let rig = Rig::healthy("queue-second");
    rig.blocks_bookings();
    let mut inbox = Inbox::new(rig.paths().state(), Knobs::default());
    let phone = Phone::new(&rig, vec![sent as Outcome]);
    let owed = [(5, ASK_TEXT), (6, "go on")];
    let bound = Knobs::default().retry_max;
    for poll in 1..=2 * bound {
        let offset = poll_all(&rig, &mut inbox, &phone, &owed);
        let notices = phone.notices();
        // The poll that gives the first ask up may try the second one already, so the second is
        // given up one poll before the end or in the last one.
        if poll < bound {
            assert!(offset < 5, "poll {poll}: {offset}");
            assert_eq!(notices.len(), 0, "poll {poll}: {notices:?}");
        } else if poll < 2 * bound - 1 {
            assert_eq!(offset, 5, "poll {poll}: the second ask has its own bound");
            assert_eq!(notices.len(), 1, "poll {poll}: {notices:?}");
        } else if poll == 2 * bound {
            assert_eq!(offset, 6, "the second ask holds the queue for ever");
            assert_eq!(notices.len(), 2, "one notice for each ask: {notices:?}");
        }
        assert!(
            notices
                .iter()
                .all(|text| is_unwatched(text) && is_about_the_ask(text)),
            "poll {poll}: {notices:?}"
        );
    }
    assert_eq!(phone.submissions().len(), 2, "both arrived");
}

// ─── G6a: the incident on disk and the retries ───────────────────────────

#[test]
fn the_incident_is_stored_private_and_in_the_present_format() {
    let mut rig = Rig::armed("stored");
    rig.minutes(10);
    assert_eq!(rig.sent().len(), 1);
    let mode = std::fs::metadata(rig.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let text = std::fs::read_to_string(rig.file()).unwrap();
    let episodes = parse_blocked(&text);
    assert!(!episodes.is_empty(), "{text}");
    assert_eq!(render_blocked(&episodes), text, "the canonical writer");
}

#[test]
fn a_refused_notice_is_tried_again_with_growing_waits_until_the_service_takes_it() {
    let mut rig = Rig::armed("retry");
    rig.fake
        .script(vec![Reply::json(500, r#"{"ok":false,"description":"no"}"#)]);
    let mut tries = Vec::new();
    for minute in 0..240_u32 {
        let before = rig.sent().len();
        rig.minutes(1);
        if rig.sent().len() > before {
            tries.push(minute);
        }
    }
    assert!(tries.len() >= 4, "it is tried again: {tries:?}");
    let waits: Vec<u32> = tries.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(
        waits.windows(2).all(|pair| pair[0] <= pair[1]) && waits.first() < waits.last(),
        "each wait is at least the one before, and they grow: {waits:?}"
    );

    // The pending notice survives the process, and one acceptance ends it.
    rig.restart_bridge(HOUR);
    rig.fake.script(vec![Reply::ok()]);
    let refused = rig.sent().len();
    rig.run(288, 300);
    assert_eq!(rig.sent().len(), refused + 1, "one accepted notice");
    is_gone(rig.sent().last().unwrap());
    rig.restart_bridge(HOUR);
    rig.quiet_later("the acceptance is stored");
}

#[test]
fn what_cleared_before_the_service_took_it_is_dropped_without_a_message() {
    let mut rig = Rig::armed("cleared");
    rig.asked(ASK);
    rig.fake
        .script(vec![Reply::json(500, r#"{"ok":false,"description":"no"}"#)]);
    rig.minutes(32);
    let tried = rig.sent();
    assert!(
        tried
            .iter()
            .any(|text| text.contains("/orchestrator restart"))
            && tried
                .iter()
                .any(|text| text.contains("answer") || text.contains("repl")),
        "both reasons were tried: {tried:?}"
    );
    rig.scanning = true;
    rig.scan();
    rig.replied(ASK);
    rig.fake.script(vec![Reply::ok()]);
    rig.quiet_later("nothing is owed any more");
}

#[test]
fn a_crash_between_the_acceptance_and_its_receipt_costs_at_most_one_duplicate() {
    let mut rig = Rig::armed("crash");
    let mut before = None;
    while rig.sent().is_empty() {
        assert!(rig.awake < 11 * 60, "no notice by ten minutes");
        before = std::fs::read(rig.file()).ok();
        rig.minutes(1);
    }
    // The process died before it could store that the service took the notice.
    std::fs::write(rig.file(), before.expect("the pending count is on disk")).unwrap();
    rig.restart_bridge(5);
    rig.later();
    let sent = rig.sent();
    assert!(sent.len() <= 2, "at most one duplicate: {sent:?}");
    rig.restart_bridge(5);
    rig.quiet_later("no second duplicate for one lost receipt");
}

#[test]
fn a_damaged_state_file_is_unknown_and_never_healthy() {
    let damages: [(&str, Damage); 5] = [
        ("empty", |file| std::fs::write(file, "").unwrap()),
        ("cut", |file| {
            std::fs::write(file, "[{\"session_id\":").unwrap();
        }),
        ("object", |file| std::fs::write(file, "{}\n").unwrap()),
        // It parses, and the present writer never wrote it: an entry is lost.
        ("dropped-entry", |file| {
            std::fs::write(file, "[{\"since\":1}]\n").unwrap();
        }),
        ("no-file", |file| {
            std::fs::remove_file(file).unwrap();
            std::fs::create_dir(file).unwrap();
        }),
    ];
    for (tag, damage) in damages {
        let mut rig = Rig::healthy(&format!("damage-{tag}"));
        rig.asked(ASK);
        rig.minutes(5);
        damage(&rig.file());
        rig.restart_bridge(5);
        rig.minutes(32);
        let sent = rig.sent();
        assert_eq!(sent.len(), 1, "{tag}: {sent:?}");
        needs_a_lead(&sent[0], &LEDGER);
        rig.is_clean(&sent[0]);
        // A file that cannot be written is no reason to repeat it every minute.
        rig.quiet_later(tag);
    }
}

#[test]
fn a_first_start_without_a_state_file_is_no_damage() {
    let mut rig = Rig::healthy("first");
    let _ = std::fs::remove_file(rig.file());
    rig.restart_bridge(5);
    rig.quiet_later("there is nothing to lose yet");
}

// ─── G8a, G9: the destination, and no touch of the seat ──────────────────

#[test]
fn a_destination_or_scope_that_no_longer_holds_stops_the_retries() {
    // The incident is pending and in its backoff when the owner changes the settings.
    let revoked: [(&str, Act); 4] = [
        ("other-chat", |rig| rig.configure("-1009999999999")),
        ("no-section", |rig| {
            std::fs::write(rig.root.join("config"), "").unwrap();
        }),
        ("no-config", |rig| {
            std::fs::remove_file(rig.root.join("config")).unwrap();
        }),
        // The bridge refuses settings with a scope that it does not know. So does the notice.
        ("no-scope", |rig| {
            rig.configure_with(CHAT, "scope = nobody\n");
        }),
    ];
    for (tag, revoke) in revoked {
        let mut rig = Rig::armed(&format!("dest-{tag}"));
        rig.fake
            .script(vec![Reply::json(500, r#"{"ok":false,"description":"no"}"#)]);
        rig.minutes(10);
        assert_eq!(rig.sent().len(), 1, "{tag}: the first try is refused");
        rig.fake.script(vec![Reply::ok()]);
        revoke(&rig);
        rig.quiet_later("no try goes out without a proven destination");
        rig.configure(CHAT);
        rig.later();
        assert_eq!(rig.sent().len(), 2, "{tag}: owed until it is accepted");
        assert_eq!(rig.chats(), [CHAT, CHAT], "{tag}");
    }
}

#[test]
fn every_scope_the_bridge_knows_covers_the_orchestrator_itself() {
    for (tag, scope) in [
        ("orchestrator", "scope = orchestrator\n"),
        ("all", "scope = all\n"),
        ("also", "scope = orchestrator\nalso = \"work\"\n"),
    ] {
        let mut rig = Rig::armed(&format!("scope-{tag}"));
        rig.configure_with(CHAT, scope);
        is_gone(&rig.told_once_between(9, 10));
        assert_eq!(rig.chats(), [CHAT], "{tag}");
    }
}

#[test]
fn the_guard_starts_no_process_and_writes_nothing_to_the_seat() {
    let mut rig = Rig::armed("untouched");
    rig.asked(ASK);
    let listing = |rig: &Rig| {
        let mut files: Vec<_> = std::fs::read_dir(rig.dir())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| (path.clone(), std::fs::read(path).ok()))
            .collect();
        files.sort();
        files
    };
    let before = listing(&rig);
    let ((), spawned) = crate::transport::spawns_during(|| rig.minutes(40));
    assert_eq!(rig.sent().len(), 2, "{:?}", rig.sent());
    assert_eq!(spawned, Vec::<Vec<String>>::new(), "no tmux, no restart");
    assert_eq!(listing(&rig), before, "no row, no question, no order");
}
