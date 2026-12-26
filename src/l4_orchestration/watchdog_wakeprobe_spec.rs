//! Acceptance spec of slice wakeprobe: a usage limit row that stands at the
//! orchestrator main never keeps it asleep. Oracle: the rulings Q1 to Q5 with
//! Q1a to Q1c, Q2a and Q2b of the brief, never the present code.
//!
//! After 60 awake minutes in which nothing ran, the seat gets one probe turn,
//! then at most one in 6 awake hours. The journal says when the last turn that
//! counts as a probe came, so a new watchdog and a second one see it too. The
//! limit itself keeps standing for every reader, and other seats see no change.
//!
//! The turn after a restart (Q1) is not here: only a real restart shows it.

use super::{
    ACTOR, Acting, Cycle, Effect, HELPER_NAME, HarnessObservation, Knobs, LIMIT_WAKE_GRACE_SECS,
    Observation, PaneState, SendHelper, Verdict, account, account_settling, limit_probe_in,
};
use crate::autoreseat::{LimitReset, Trigger};
use crate::events::Event;
use crate::harness_state::HarnessState;
use crate::inventory::ServerId;
use crate::procs::Descendancy;
use crate::time::Timestamp;
use crate::watchdog::{
    DoneProgress, HumanPrompt, LIMIT_PROBE_ACTION, RESTART_TURN_ACTION, Suspensions,
    SweepObservation, Throttle, WaitProgress,
};
use std::path::PathBuf;

const T0: i64 = 1_800_000_000;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const NOTICE: &str = "You've hit your weekly limit · resets Dec 29 at 3pm";
const MENU: &str = include_str!(
    "../../tests/fixtures/claude-limit-menu/claude-limit-menu-fable-2026-12-25-180col.txt"
);

/// The orchestrator main at `now`: an old limit row, an empty box, no turn, and
/// an overview that is due.
fn row(now: i64) -> Observation {
    let clock =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(now.try_into().expect("an epoch"));
    Observation {
        now_epoch: now,
        hash: 7,
        harness: HarnessObservation {
            frame: HarnessState::Idle,
            human_draft: false,
            durable_stale: false,
            declaration: None,
        },
        identity: 1,
        is_dead: false,
        throttle: Some(Throttle::LimitReached),
        limit_notice: Some(NOTICE.to_owned()),
        auto_continue: false,
        limit_reset: None,
        limit_woke_journal: None,
        limit_probed: None,
        limit_menu: false,
        human_prompt: None,
        capture_ok: true,
        throttle_quota: None,
        quiet: None,
        ended_wait: None,
        done_progress: DoneProgress::None,
        wait_progress: WaitProgress::None,
        wait_rung: 0,
        wait_ends_elsewhere: false,
        target_moved: None,
        descendancy: Descendancy::Present,
        launch_attempt: crate::tmux::Evidence::Silent,
        outstanding_alert: None,
        unreachable: false,
        failed_elsewhere: false,
        prompt_named: false,
        start: None,
        last_actor_event_age_secs: 0,
        declared_age_secs: 0,
        suspended: Suspensions::default(),
        sweep: Some(SweepObservation::new(clock, None)),
        own_work: crate::session::OwnWork::default(),
        auto_in_flight: None,
        auto_deadline: None,
    }
}

fn busy(now: i64) -> Observation {
    let mut seen = row(now);
    seen.harness.frame = HarnessState::Busy;
    seen
}

/// The row is gone.
fn clear(now: i64) -> Observation {
    Observation {
        throttle: None,
        limit_notice: None,
        ..row(now)
    }
}

fn count(effects: &[Effect], wanted: &Effect) -> usize {
    effects.iter().filter(|effect| *effect == wanted).count()
}

fn probes(effects: &[Effect]) -> usize {
    count(effects, &Effect::LimitProbe)
}

fn actions(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Emit { action, .. } => Some(*action),
            _ => None,
        })
        .collect()
}

/// The seat over time. `carry` is the memory of one watchdog. `probed` and
/// `slept` stand in the journal, which every watchdog reads.
#[derive(Default, Clone)]
struct Seat {
    carry: PaneState,
    probed: Option<i64>,
    slept: Vec<Event>,
    /// When a probe was due. Each one is delivered at once.
    sent: Vec<i64>,
    /// The journal rows booked on the way.
    rows: Vec<String>,
}

impl Seat {
    /// One cycle of the watchdog whose memory is `carry`.
    fn look(&mut self, seen: Observation) -> Verdict {
        let now = seen.now_epoch;
        let seen = Observation {
            limit_probed: self.probed,
            suspended: Suspensions::read(&self.slept),
            ..seen
        };
        let booked = account(&self.carry, &seen, &Knobs::default());
        self.carry = booked.next;
        self.rows
            .extend(actions(&booked.effects).into_iter().map(str::to_owned));
        match probes(&booked.effects) {
            0 => {}
            1 => {
                self.sent.push(now);
                self.probed = Some(now);
            }
            more => panic!("{more} probes in one cycle at {now}"),
        }
        booked.verdict
    }

    /// One look a minute from `from` up to and without `to`.
    fn watch(&mut self, from: i64, to: i64, seen: fn(i64) -> Observation) {
        for now in (from..to).step_by(60) {
            self.look(seen(now));
        }
    }

    /// The machine sleeps from `from` to `to`; the watchdog writes it down.
    fn sleep(&mut self, from: i64, to: i64) {
        self.slept.push(event(
            to,
            &format!(
                r#""action":"host-suspended","summary":"suspended {secs}s: wall clock +{secs}s, monotonic clock +0s""#,
                secs = to - from
            ),
        ));
    }
}

/// One journal row of the watchdog.
fn event(at: i64, rest: &str) -> Event {
    let line = format!(
        r#"{{"ts":"{}","actor":"{ACTOR}",{rest}}}"#,
        Timestamp::from_epoch(at)
    );
    Event::parse_line(&line).unwrap_or_else(|why| panic!("a journal row, {why:?}: {line}"))
}

/// Q2 and Q5: 60 minutes, then every 6 hours, and the limit stays a limit.
#[test]
fn a_standing_limit_row_gets_a_probe_after_an_hour_and_then_every_six_hours() {
    let mut seat = Seat::default();
    for now in (T0..T0 + 20 * HOUR).step_by(60) {
        assert_eq!(seat.look(row(now)), Verdict::Limit, "still a limit");
    }
    assert_eq!(
        seat.sent,
        [T0 + HOUR, T0 + 7 * HOUR, T0 + 13 * HOUR, T0 + 19 * HOUR]
    );
    assert_eq!(
        seat.rows,
        ["limit"],
        "one episode, never cleared by a probe"
    );
}

/// The clock stands while the machine sleeps.
#[test]
fn only_awake_time_brings_a_probe() {
    let mut seat = Seat::default();
    seat.watch(T0, T0 + 30 * MINUTE, row);
    seat.sleep(T0 + 30 * MINUTE, T0 + 9 * HOUR);
    seat.watch(T0 + 9 * HOUR, T0 + 10 * HOUR, row);
    let first = T0 + 9 * HOUR + 30 * MINUTE;
    assert_eq!(seat.sent, [first], "30 minutes before and 30 after");

    let nap = first + 2 * HOUR;
    seat.watch(T0 + 10 * HOUR, nap, row);
    seat.sleep(nap, nap + 8 * HOUR);
    seat.watch(nap + 8 * HOUR, nap + 13 * HOUR, row);
    assert_eq!(
        seat.sent,
        [first, nap + 12 * HOUR],
        "2 hours before the night and 4 after"
    );
}

/// "While nothing ran": a turn under the old row starts the hour again.
#[test]
fn a_turn_under_the_row_starts_the_hour_again() {
    let mut seat = Seat::default();
    seat.watch(T0, T0 + 50 * MINUTE, row);
    seat.watch(T0 + 50 * MINUTE, T0 + 80 * MINUTE, busy);
    let ended = T0 + 80 * MINUTE;
    seat.watch(ended, ended + 2 * HOUR, row);
    assert_eq!(seat.sent.len(), 1, "{:?}", seat.sent);
    assert!(
        (ended + HOUR - MINUTE..=ended + HOUR).contains(&seat.sent[0]),
        "an hour after the last look at the turn: {:?}",
        seat.sent
    );
}

/// Every look that is no empty box, or no look at all.
fn not_free(due: i64) -> Vec<(&'static str, Observation)> {
    let menu = crate::watchdog::throttle_class(MENU, "claude");
    assert_eq!(menu, Some(Throttle::LimitReached), "the drawn menu");
    let mut draft = row(due);
    draft.harness.human_draft = true;
    let mut unknown = row(due);
    unknown.harness.frame = HarnessState::Unknown;
    vec![
        ("a running turn", busy(due)),
        ("a draft of a person", draft),
        ("an unknown screen", unknown),
        (
            "the limit menu",
            Observation {
                throttle: menu,
                limit_menu: true,
                limit_notice: crate::watchdog::limit_notice(MENU, "claude"),
                human_prompt: crate::watchdog::human_prompt_class(MENU, "claude"),
                harness: HarnessObservation {
                    frame: crate::harness_state::classify(MENU, crate::tool::ToolKind::Claude),
                    ..row(due).harness
                },
                ..row(due)
            },
        ),
        (
            "the menu over the same row",
            Observation {
                limit_menu: true,
                ..row(due)
            },
        ),
        (
            "a question",
            Observation {
                human_prompt: Some(HumanPrompt {
                    kind: crate::watchdog::DialogKind::FolderTrust,
                    warnings: Vec::new(),
                    question: "Trust this folder?".to_owned(),
                    keys: "Enter".to_owned(),
                    trust: None,
                    dismiss: false,
                    differs: None,
                }),
                ..row(due)
            },
        ),
        (
            "a failed read",
            Observation {
                capture_ok: false,
                throttle: None,
                limit_notice: None,
                ..row(due)
            },
        ),
        (
            "a running move",
            Observation {
                auto_in_flight: Some(Trigger::Limit),
                ..row(due)
            },
        ),
    ]
}

/// Q1c: Claude goes on by itself at the reset, and a probe could disturb that.
/// Six hours of it bring none. Once a look shows it gone, the probe is due.
#[test]
fn an_armed_automatic_resume_gets_no_probe_while_it_stands() {
    let mut seat = Seat::default();
    seat.watch(T0, T0 + 7 * HOUR, |now| Observation {
        auto_continue: true,
        ..row(now)
    });
    assert!(seat.sent.is_empty(), "{:?}", seat.sent);
    seat.watch(T0 + 7 * HOUR, T0 + 8 * HOUR + MINUTE, row);
    assert_eq!(seat.sent.len(), 1, "{:?}", seat.sent);
}

/// Q1b: only an empty box, read in this cycle, takes a probe.
#[test]
fn a_box_that_is_not_free_gets_no_probe() {
    let due = T0 + HOUR;
    let mut ready = Seat::default();
    ready.watch(T0, due, row);
    assert!(ready.sent.is_empty(), "not before the hour");
    let mut control = ready.clone();
    control.look(row(due));
    assert_eq!(control.sent, [due], "control: the free box takes it");

    for (what, seen) in not_free(due) {
        let mut seat = ready.clone();
        seat.look(seen);
        assert!(seat.sent.is_empty(), "{what}");
    }
    // A draft holds the probe and does not cost it.
    let mut late = ready.clone();
    let mut draft = row(due);
    draft.harness.human_draft = true;
    late.look(draft);
    late.look(row(due + MINUTE));
    assert_eq!(late.sent, [due + MINUTE]);
}

/// Q4: a seat without the sweep of the orchestrator sees no change.
#[test]
fn every_other_seat_gets_no_probe() {
    let mut seat = Seat::default();
    seat.watch(T0, T0 + 24 * HOUR, |now| Observation {
        sweep: None,
        ..row(now)
    });
    assert!(seat.sent.is_empty(), "{:?}", seat.sent);
}

/// The 6 hours stand in the journal, not in the memory of one watchdog.
#[test]
fn a_new_watchdog_keeps_the_six_hours() {
    let mut seat = Seat::default();
    seat.watch(T0, T0 + 2 * HOUR, row);
    assert_eq!(seat.sent, [T0 + HOUR]);
    seat.carry = PaneState::default();
    seat.watch(T0 + 2 * HOUR, T0 + 8 * HOUR, row);
    assert_eq!(seat.sent, [T0 + HOUR, T0 + 7 * HOUR]);
}

/// Q3: two watchdogs that look at the same seat give one probe together.
#[test]
fn two_watchdogs_give_one_probe() {
    let mut seat = Seat::default();
    let mut other = PaneState::default();
    for now in (T0..T0 + 8 * HOUR).step_by(60) {
        seat.look(row(now));
        std::mem::swap(&mut seat.carry, &mut other);
        seat.look(row(now + 20));
        std::mem::swap(&mut seat.carry, &mut other);
    }
    assert_eq!(seat.sent.len(), 2, "{:?}", seat.sent);
    assert_eq!(seat.sent[1] - seat.sent[0], 6 * HOUR);
}

/// Q2a: the turn after a restart is the first probe, so the next one comes 6
/// hours after it. The new start sees the old row for the first time.
#[test]
fn after_the_turn_of_a_restart_the_next_probe_comes_six_hours_later() {
    let turned = T0 - MINUTE;
    let mut seat = Seat {
        probed: Some(turned),
        ..Seat::default()
    };
    seat.watch(T0 - MINUTE, T0 + 7 * HOUR, row);
    assert_eq!(seat.sent, [turned + 6 * HOUR]);
}

/// Q4: the wake at the reset stays, and the two never come together.
#[test]
fn the_wake_at_the_reset_comes_alone() {
    let due = T0 + HOUR;
    let mut seat = Seat::default();
    seat.watch(T0, due, row);
    let at = due - LIMIT_WAKE_GRACE_SECS;
    let seen = Observation {
        limit_reset: Some(LimitReset { at, short: true }),
        ..row(due)
    };
    let booked = account(&seat.carry, &seen, &Knobs::default());
    assert_eq!(count(&booked.effects, &Effect::LimitWake { reset: at }), 1);
    assert_eq!(probes(&booked.effects), 0, "one turn, not two");
}

/// A probe types into the seat, so the settle after a wake of the machine
/// holds it, and the next free cycle books it.
#[test]
fn the_settle_after_a_sleep_holds_the_probe_and_does_not_spend_it() {
    let due = T0 + HOUR;
    let mut seat = Seat::default();
    seat.watch(T0, due, row);
    let held = account_settling(
        &seat.carry,
        &row(due),
        &Knobs::default(),
        None,
        &super::Activity::default(),
        true,
    );
    assert_eq!(probes(&held.effects), 0);
    seat.carry = held.next;
    seat.look(row(due + MINUTE));
    assert_eq!(seat.sent, [due + MINUTE]);
}

/// A limit that ended needs no probe, and a new row gets its own hour.
#[test]
fn a_row_that_is_gone_ends_the_wait() {
    let mut seat = Seat::default();
    seat.watch(T0, T0 + 50 * MINUTE, row);
    seat.watch(T0 + 50 * MINUTE, T0 + 2 * HOUR, clear);
    let again = T0 + 2 * HOUR;
    seat.watch(again, again + HOUR, row);
    assert!(seat.sent.is_empty(), "{:?}", seat.sent);
    seat.look(row(again + HOUR));
    assert_eq!(seat.sent, [again + HOUR]);
}

/// Q2a and Q2b: which rows of the journal count as a probe.
#[test]
fn the_journal_says_which_turn_counts_as_a_probe() {
    let main = r#""target":"orchestrator""#;
    let read = |rows: &[Event]| limit_probe_in(rows, ("ops", "main", "orchestrator"));
    let probe = event(
        T0,
        &format!(r#""action":"{LIMIT_PROBE_ACTION}",{main},"summary":"probe""#),
    );
    let unconfirmed = event(
        T0 + 1,
        &format!(r#""action":"{LIMIT_PROBE_ACTION}",{main},"summary":"[unconfirmed] probe""#),
    );
    let restarted = event(
        T0 + 2,
        &format!(r#""action":"{RESTART_TURN_ACTION}",{main},"summary":"restarted by a peer""#),
    );
    let question = |at: i64, outcome: &str| {
        event(
            at,
            &format!(
                r#""action":"orchestrator-question-result",{main},"target_slot":"main","target_session":"ops","ref":"q","outcome":"{outcome}","summary":"{outcome}""#
            ),
        )
    };
    let asked = event(
        T0 + 3,
        &format!(r#""action":"orchestrator-question",{main},"ref":"q","summary":"health check""#),
    );
    assert_eq!(read(&[]), None);
    for (what, counted, at) in [
        ("a probe", &probe, T0),
        ("a probe that may have landed", &unconfirmed, T0 + 1),
        ("the turn after a restart", &restarted, T0 + 2),
        (
            "a delivered question of a peer",
            &question(T0 + 4, "delivered"),
            T0 + 4,
        ),
    ] {
        assert_eq!(read(std::slice::from_ref(counted)), Some(at), "{what}");
    }
    let elsewhere = event(
        T0 + 5,
        &format!(r#""action":"{LIMIT_PROBE_ACTION}","target":"scout","summary":"probe""#),
    );
    let wake = event(
        T0 + 6,
        &format!(r#""action":"limit-wake",{main},"ref":"1","summary":"wake""#),
    );
    let forged = Event::parse_line(&format!(
        r#"{{"ts":"{}","actor":"scout","action":"{LIMIT_PROBE_ACTION}",{main},"summary":"probe"}}"#,
        Timestamp::from_epoch(T0 + 7)
    ))
    .expect("a row of a seat");
    for (what, other) in [
        ("a question without its result", &asked),
        ("a refused question", &question(T0 + 4, "refused")),
        ("a probe of another seat", &elsewhere),
        ("a nudge of another kind", &wake),
        ("a row that no watchdog wrote", &forged),
    ] {
        assert_eq!(read(std::slice::from_ref(other)), None, "{what}");
    }
    assert_eq!(
        read(&[
            probe,
            restarted,
            asked,
            question(T0 + 4, "delivered"),
            elsewhere
        ]),
        Some(T0 + 4),
        "the newest one"
    );
}

/// One scratch session directory, removed with the test.
struct Scratch(PathBuf);

impl Scratch {
    /// With a send helper that keeps what it is given and answers `code`. A
    /// delivered text becomes a journal row, as the real helper writes it.
    fn new(tag: &str, code: u8) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("ae-wakeprobe-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let script = format!(
            "#!/bin/sh\nd=$(dirname \"$0\")\necho call >> \"$d/calls\"\nprintf '%s\\n' \"$*\" >> \"$d/text\"\n[ {code} = 0 ] || exit {code}\n\
             printf '{{\"ts\":\"{ts}\",\"actor\":\"watchdog\",\"action\":\"%s\",\"target\":\"orchestrator\",\"summary\":\"%s\"}}\\n' \"$_AE_EVENT_ACTION\" \"$_AE_EVENT_SUMMARY\" >> \"$d/events.jsonl\"\n",
            ts = Timestamp::from_epoch(T0)
        );
        let send = dir.join(HELPER_NAME);
        std::fs::write(&send, script).expect("the fake helper");
        std::fs::set_permissions(&send, std::fs::Permissions::from_mode(0o755)).expect("exec");
        Self(dir)
    }

    fn text(&self, name: &str) -> String {
        match crate::store::read_source(&self.0.join(name)) {
            crate::store::SourceRead::Ready(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            _ => String::new(),
        }
    }

    fn journal(&self) -> Vec<Event> {
        self.text("events.jsonl")
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .collect()
    }

    /// Deliver the probe that `seen` earned.
    fn deliver(&self, seen: &Observation, state: &mut PaneState) {
        let helper = SendHelper::for_session(&self.0);
        let server = ServerId::Ambient;
        let cycle = Cycle {
            knobs: Knobs::default(),
            meta_dir: &self.0,
            helper: &helper,
            server: &server,
            session: "ops",
            goal: None,
            roster: Vec::new(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: true,
            launch_ids: Vec::new(),
            started: None,
            settled: None,
        };
        let on = Acting {
            agent: "orchestrator",
            slot: "main",
            pane: "%0",
            seen,
            events: &[],
            overview: None,
        };
        cycle
            .apply(&Effect::LimitProbe, &on, state, &mut Vec::new())
            .expect("a delivery is booked, never raised");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Q5: one probe is one row, and the reader above finds it.
#[test]
fn a_delivered_probe_is_one_journal_row_and_says_what_to_do() {
    let scratch = Scratch::new("delivered", 0);
    let mut state = PaneState::default();
    scratch.deliver(&row(T0 + HOUR), &mut state);
    let rows = scratch.journal();
    assert_eq!(rows.len(), 1, "{}", scratch.text("events.jsonl"));
    assert_eq!(rows[0].action, LIMIT_PROBE_ACTION);
    assert_eq!(
        limit_probe_in(&rows, ("ops", "main", "orchestrator")),
        Some(T0)
    );
    let text = scratch.text("text").to_lowercase();
    assert!(
        text.contains("limit") && text.contains("overview"),
        "why it comes and how to go on: {text}"
    );
}

/// A refused delivery writes no row and is tried again, but not in every cycle
/// of six hours: `undelivered_max` bounds it, as it bounds the wake at a reset.
#[test]
fn a_refused_probe_is_tried_again_and_stays_bounded() {
    let scratch = Scratch::new("refused", 3);
    let mut state = PaneState::default();
    for now in (T0..T0 + 6 * HOUR).step_by(60) {
        let seen = row(now);
        let booked = account(&state, &seen, &Knobs::default());
        state = booked.next;
        for _ in 0..probes(&booked.effects) {
            scratch.deliver(&seen, &mut state);
        }
    }
    let tried = scratch.text("calls").lines().count();
    let most = usize::try_from(Knobs::default().undelivered_max).expect("a small bound");
    assert!((2..=most).contains(&tried), "tried {tried} times");
    assert!(scratch.journal().is_empty(), "nothing was delivered");
}
