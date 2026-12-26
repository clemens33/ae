//! Acceptance spec of slice wakeprobe: a usage limit row that stands at the
//! orchestrator main never keeps it asleep. Oracle: the final rulings G1 to G6
//! with G2a, G2b, Q1b and Q1c of the brief, never the present code.
//!
//! The watchdog of the orchestrator's own session types one probe turn into the
//! free box: two minutes after a new start of the tool, after 60 awake minutes
//! in which nothing ran, or 6 awake hours after the last probe. The journal says
//! when the last probe came. The limit itself keeps standing for every reader,
//! and other seats see no change.

use super::quota_carry::probe_history;
use super::{
    ACTOR, Acting, Cycle, Effect, HELPER_NAME, HarnessObservation, Knobs, LIMIT_WAKE_GRACE_SECS,
    Observation, PaneState, SendHelper, Verdict, account, account_settling, limit_probe_in,
};
use crate::autoreseat::{LimitReset, Trigger};
use crate::events::{Event, REACHABLE_AGAIN, UNREACHABLE};
use crate::harness_state::HarnessState;
use crate::inventory::ServerId;
use crate::procs::Descendancy;
use crate::time::Timestamp;
use crate::watchdog::{
    DoneProgress, HumanPrompt, LIMIT_PROBE_ACTION, LIMIT_PROBE_TEXT, Suspensions, SweepObservation,
    Throttle, WaitProgress, reach_landing,
};
use std::path::PathBuf;

const T0: i64 = 1_800_000_000;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
/// The proven start of the tool, as the cycle names it.
const START: &str = "main:0199c0de-aaaa-4890-abcd-ef0123456789:4242";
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
        limit_started: None,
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

/// A turn before any limit was drawn.
fn works(now: i64) -> Observation {
    Observation {
        throttle: None,
        limit_notice: None,
        ..busy(now)
    }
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

/// The seat over time. `carry` is the memory of one watchdog. `probed`,
/// `started` and `slept` stand in the journal, which every watchdog reads.
#[derive(Default, Clone)]
struct Seat {
    carry: PaneState,
    probed: Option<i64>,
    /// When the proven start of the tool began, if the journal names it.
    started: Option<i64>,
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
            limit_started: self.started,
            // Another start has another process.
            start: self
                .started
                .map(|at| format!("main:0199c0de-aaaa-4890-abcd-ef0123456789:{}", at / MINUTE)),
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

/// G2 (ii) and (iii), G6: 60 minutes, then every 6 hours, and the limit stays a limit.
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

/// G2 (ii): a turn under the old row starts the hour again.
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

/// G6: a seat without the sweep of the orchestrator sees no change.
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

/// G2 (i): the tool of a new start gets its turn once it is two minutes old,
/// also inside the six hours of an earlier probe, and then no second one.
#[test]
fn every_new_start_gets_one_probe_after_two_minutes() {
    for (what, probed) in [
        ("no probe before", None),
        ("a probe an hour before the start", Some(T0 - HOUR)),
    ] {
        let mut seat = Seat {
            probed,
            started: Some(T0),
            ..Seat::default()
        };
        seat.watch(T0, T0 + 2 * MINUTE, row);
        assert!(seat.sent.is_empty(), "{what}: too young: {:?}", seat.sent);
        seat.watch(T0 + 2 * MINUTE, T0 + 5 * MINUTE, row);
        assert_eq!(seat.sent.len(), 1, "{what}: {:?}", seat.sent);
        let first = seat.sent[0];
        seat.watch(T0 + 5 * MINUTE, first + 6 * HOUR + MINUTE, row);
        assert_eq!(seat.sent, [first, first + 6 * HOUR], "{what}");
        // The next start waits neither for the six hours nor for the hour after
        // a turn of the start before it.
        let again = first + 7 * HOUR;
        seat.look(works(again - MINUTE));
        seat.started = Some(again);
        seat.watch(again, again + 5 * MINUTE, row);
        assert_eq!(seat.sent.len(), 3, "{what}: {:?}", seat.sent);
    }
}

/// The two minutes of a start are awake minutes too.
#[test]
fn a_start_does_not_grow_older_while_the_machine_sleeps() {
    let mut seat = Seat {
        started: Some(T0),
        ..Seat::default()
    };
    seat.look(row(T0));
    let woken = T0 + 9 * HOUR;
    seat.sleep(T0 + MINUTE, woken);
    seat.look(row(woken));
    assert!(seat.sent.is_empty(), "one awake minute old");
    seat.watch(woken + MINUTE, woken + 5 * MINUTE, row);
    assert_eq!(seat.sent.len(), 1, "{:?}", seat.sent);
    assert!(
        seat.sent[0] <= woken + 2 * MINUTE,
        "the second awake minute: {:?}",
        seat.sent
    );
}

/// A new watchdog at a start that had its probe adds none.
#[test]
fn a_start_that_had_its_probe_waits_six_hours() {
    let probed = T0 - 5 * MINUTE;
    let mut seat = Seat {
        probed: Some(probed),
        started: Some(T0 - 10 * MINUTE),
        ..Seat::default()
    };
    seat.watch(T0, T0 + 7 * HOUR, row);
    assert_eq!(seat.sent, [probed + 6 * HOUR]);
}

/// G2b: a seat that worked and then meets its limit gets no turn at once. The
/// hour after its last turn counts.
#[test]
fn a_start_that_worked_before_its_limit_waits_the_hour() {
    let ended = T0 + 3 * HOUR;
    let mut seat = Seat {
        started: Some(T0),
        ..Seat::default()
    };
    seat.watch(T0, ended, works);
    seat.watch(ended, ended + 2 * HOUR, row);
    assert_eq!(seat.sent.len(), 1, "{:?}", seat.sent);
    assert!(
        (ended + HOUR - MINUTE..=ended + HOUR).contains(&seat.sent[0]),
        "an hour after the last look at the turn: {:?}",
        seat.sent
    );
}

/// G2a: the short turn of the probe itself does not start the hour again.
#[test]
fn the_turn_of_a_probe_does_not_bring_the_next_one() {
    let first = T0 + HOUR;
    let mut seat = Seat::default();
    seat.watch(T0, first + MINUTE, row);
    assert_eq!(seat.sent, [first]);
    seat.watch(first + MINUTE, first + 3 * MINUTE, busy);
    seat.watch(first + 3 * MINUTE, first + 7 * HOUR, row);
    assert_eq!(seat.sent, [first, first + 6 * HOUR]);
}

/// G6: the wake at the reset stays, and the two never come together.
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

/// G1 and G4: only a probe that may have reached the seat counts.
#[test]
fn the_journal_says_when_the_last_probe_came() {
    let main = r#""target":"orchestrator""#;
    let read = |rows: &[Event]| limit_probe_in(rows, ("ops", "main", "orchestrator"));
    let probe = |at: i64, target: &str, said: &str| {
        event(
            at,
            &format!(
                r#""action":"{LIMIT_PROBE_ACTION}",{target},"ref":"{START}","summary":"{said}""#
            ),
        )
    };
    let landed = probe(T0, main, "probe");
    let unconfirmed = probe(T0 + 1, main, "[unconfirmed] probe");
    let elsewhere = probe(T0 + 2, r#""target":"scout""#, "probe");
    let wake = event(
        T0 + 3,
        &format!(r#""action":"limit-wake",{main},"ref":"1","summary":"wake""#),
    );
    let question = event(
        T0 + 4,
        &format!(
            r#""action":"orchestrator-question-result",{main},"ref":"q","outcome":"delivered","summary":"delivered""#
        ),
    );
    let forged = Event::parse_line(&format!(
        r#"{{"ts":"{}","actor":"scout","action":"{LIMIT_PROBE_ACTION}",{main},"summary":"probe"}}"#,
        Timestamp::from_epoch(T0 + 5)
    ))
    .expect("a row of a seat");
    assert_eq!(read(&[]), None);
    for (what, other) in [
        ("a probe of another seat", &elsewhere),
        ("a nudge of another kind", &wake),
        ("a question of a peer", &question),
        ("a row that no watchdog wrote", &forged),
    ] {
        assert_eq!(read(std::slice::from_ref(other)), None, "{what}");
    }
    for (what, counted, at) in [
        ("a delivered probe", &landed, T0),
        ("an unconfirmed one alone", &unconfirmed, T0 + 1),
    ] {
        assert_eq!(read(std::slice::from_ref(counted)), Some(at), "{what}");
    }
    let refused = event(
        T0 + 6,
        &format!(
            r#""action":"{LIMIT_PROBE_ACTION}",{main},"ref":"{START}","outcome":"refused","summary":"refused""#
        ),
    );
    assert_eq!(read(std::slice::from_ref(&refused)), None, "a refused try");
    let all = [
        landed,
        unconfirmed,
        elsewhere,
        wake,
        question,
        forged,
        refused,
    ];
    assert_eq!(read(&all), Some(T0 + 1), "the newest that may have landed");
}

/// One scratch session directory, removed with the test.
struct Scratch(PathBuf);

impl Scratch {
    /// With a send helper that keeps what it is given and answers `code`. As the
    /// real one, it refuses without a row, and a paste that it could not confirm
    /// ends with 0 and has `mark` before the summary of its row.
    fn new(tag: &str, code: u8, mark: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("ae-wakeprobe-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let script = format!(
            "#!/bin/sh\nd=$(dirname \"$0\")\necho call >> \"$d/calls\"\nprintf '%s\\n' \"$*\" >> \"$d/text\"\n[ {code} = 0 ] || exit {code}\n\
             printf '{{\"ts\":\"{ts}\",\"actor\":\"watchdog\",\"action\":\"%s\",\"target\":\"orchestrator\",\"ref\":\"%s\",\"summary\":\"{mark}%s\"}}\\n' \"$_AE_EVENT_ACTION\" \"$_AE_EVENT_REF\" \"$_AE_EVENT_SUMMARY\" >> \"$d/events.jsonl\"\n",
            ts = Timestamp::from_epoch(T0 + HOUR)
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

/// G3 and G4: one probe is one row that names the start, and one line of text.
#[test]
fn a_delivered_probe_is_one_journal_row_and_says_what_to_do() {
    let scratch = Scratch::new("delivered", 0, "");
    let mut state = PaneState::default();
    let seen = Observation {
        start: Some(START.to_owned()),
        ..row(T0 + HOUR)
    };
    scratch.deliver(&seen, &mut state);
    let rows = scratch.journal();
    assert_eq!(rows.len(), 1, "{}", scratch.text("events.jsonl"));
    assert_eq!(rows[0].action, LIMIT_PROBE_ACTION);
    assert_eq!(
        limit_probe_in(&rows, ("ops", "main", "orchestrator")),
        Some(T0 + HOUR)
    );
    assert_eq!(rows[0].reference.as_deref(), Some(START));
    let text = scratch.text("text");
    assert!(text.contains(LIMIT_PROBE_TEXT), "{text}");
    assert_eq!(LIMIT_PROBE_TEXT.lines().count(), 1, "one line");
    let said = LIMIT_PROBE_TEXT.to_lowercase();
    for (what, words) in [
        ("what ae did", &["checked", "started"][..]),
        ("the row can be old", &["old"][..]),
        ("which row", &["limit"][..]),
        ("what to read", &["ae brief"][..]),
        ("to go on", &["continue", "go on", "carry on"][..]),
    ] {
        assert!(
            words.iter().any(|word| said.contains(word)),
            "{what}: {said}"
        );
    }
}

/// The checked delivery could not confirm the paste. It may have reached the
/// seat, so it is the one probe, and no second turn follows it.
#[test]
fn an_unconfirmed_probe_is_counted_and_not_repeated() {
    let scratch = Scratch::new("unconfirmed", 0, "[unconfirmed] ");
    let mut state = PaneState::default();
    let last = || limit_probe_in(&scratch.journal(), ("ops", "main", "orchestrator"));
    for now in (T0..T0 + 3 * HOUR).step_by(60) {
        let seen = Observation {
            limit_probed: last(),
            start: Some(START.to_owned()),
            ..row(now)
        };
        let booked = account(&state, &seen, &Knobs::default());
        state = booked.next;
        for _ in 0..probes(&booked.effects) {
            scratch.deliver(&seen, &mut state);
        }
    }
    assert_eq!(scratch.text("calls").lines().count(), 1, "typed once");
    let rows = scratch.journal();
    assert_eq!(rows.len(), 1, "{}", scratch.text("events.jsonl"));
    assert!(
        rows[0]
            .summary
            .as_deref()
            .is_some_and(|said| said.starts_with("[unconfirmed] ")),
        "SETUP: {:?}",
        rows[0]
    );
    assert_eq!(last(), Some(T0 + HOUR), "it counts");
}

/// G4: a refused delivery is no counted probe. It is tried again, but never more
/// than three times in any six awake hours, and the seat is not left alone for
/// good. Each try is one row with its start and its result.
#[test]
fn a_refused_probe_is_tried_again_and_stays_bounded() {
    let scratch = Scratch::new("refused", 3, "");
    let mut state = PaneState::default();
    let mut journal = Seat::default();
    let mut tries: Vec<i64> = Vec::new();
    // Three awake hours, a night of eight hours, and seventeen more.
    let (dusk, night) = (3 * HOUR, 8 * HOUR);
    for awake in (0..20 * HOUR).step_by(60) {
        if awake == dusk {
            journal.sleep(T0 + dusk, T0 + dusk + night);
        }
        let now = T0 + awake + if awake < dusk { 0 } else { night };
        let seen = Observation {
            start: Some(START.to_owned()),
            suspended: Suspensions::read(&journal.slept),
            ..row(now)
        };
        let booked = account(&state, &seen, &Knobs::default());
        state = booked.next;
        for _ in 0..probes(&booked.effects) {
            scratch.deliver(&seen, &mut state);
            tries.push(awake);
        }
    }
    assert_eq!(tries.first(), Some(&HOUR), "{tries:?}");
    assert!(
        tries.iter().filter(|at| **at < 7 * HOUR).count() > 1,
        "it is tried again: {tries:?}"
    );
    assert!(
        tries.windows(4).all(|four| four[3] - four[0] >= 6 * HOUR),
        "at most three in any six awake hours: {tries:?}"
    );
    let end = 20 * HOUR;
    let ends = tries.iter().skip(1).chain([&end]);
    for (one, next) in tries.iter().zip(ends) {
        assert!(next - one <= 6 * HOUR + MINUTE, "left alone: {tries:?}");
    }
    let typed = scratch.text("calls").lines().count();
    assert_eq!(typed, tries.len(), "one delivery for each try");
    let rows = scratch.journal();
    assert_eq!(rows.len(), tries.len(), "{}", scratch.text("events.jsonl"));
    for row in &rows {
        assert_eq!(row.action, LIMIT_PROBE_ACTION);
        assert_eq!(row.reference.as_deref(), Some(START));
        assert_eq!(row.outcome.as_deref(), Some("refused"));
    }
    assert_eq!(
        limit_probe_in(&rows, ("ops", "main", "orchestrator")),
        None,
        "nothing was delivered"
    );
}

/// Slice probefollow, P1: a probe counts like the other turns of the watchdog. One that
/// landed ends the alert that the seat cannot be reached, for every reader, and the
/// watchdog says so once. An unconfirmed one proves nothing. A refused one typed nothing.
/// As for the wake at the reset, a submit that nobody could verify ends this alert, but
/// it is no landing for the stricter count of the refused deliveries.
#[test]
fn only_a_probe_that_landed_ends_the_unreachable_alert() {
    let alert = event(
        T0,
        &format!(
            r#""action":"alert","target":"orchestrator","summary":"{UNREACHABLE} — 3 attempts""#
        ),
    );
    let stands = |rows: &[Event]| {
        crate::session::alerts_since_in(rows, "ops", "main", "orchestrator", None).unreachable()
    };
    assert!(stands(std::slice::from_ref(&alert)), "SETUP: it stands");
    // The mark stands at the start of the summary, so this one adds a field to the row.
    let unverified = r#"probe","unverifiable":"unmodelled "#;
    for (tag, code, mark, [pasted, landed, reached]) in [
        ("alert-landed", 0, "", [true, true, true]),
        ("alert-unverified", 0, unverified, [true, true, false]),
        ("alert-doubt", 0, "[unconfirmed] ", [true, false, false]),
        ("alert-refused", 3, "", [false, false, false]),
    ] {
        let scratch = Scratch::new(tag, code, mark);
        let seen = Observation {
            start: Some(START.to_owned()),
            unreachable: true,
            ..row(T0 + HOUR)
        };
        scratch.deliver(&seen, &mut PaneState::default());
        let rows = scratch.journal();
        let probe = rows
            .iter()
            .find(|row| row.action == LIMIT_PROBE_ACTION)
            .expect("the row of the probe");
        assert_eq!(
            probe.unverifiable.is_some(),
            mark == unverified,
            "SETUP: {probe:?}"
        );
        assert_eq!(crate::events::pasted_turn(probe), pasted, "{tag}: a paste");
        assert_eq!(crate::events::landed(probe), landed, "{tag}: it landed");
        assert_eq!(reach_landing(probe), reached, "{tag}: the strict count");
        assert_eq!(
            stands(&[alert.clone(), probe.clone()]),
            !landed,
            "{tag}: whether the alert stands"
        );
        let told = rows.iter().filter(|row| {
            let said = row.summary.as_deref().unwrap_or_default();
            row.action == "alert-cleared" && said.starts_with(REACHABLE_AGAIN)
        });
        assert_eq!(told.count(), usize::from(landed), "{tag}: {rows:?}");
    }
}

/// Slice probefollow, P3: the bound of the refused tries stands in the journal. A new
/// watchdog after the first, the second or the third try adds none to the three in six
/// hours, and the seat is not left alone for good.
#[test]
fn a_new_watchdog_keeps_the_bound_of_the_refused_tries() {
    let seat = ("ops", "main", "orchestrator");
    for ended in 1..=3 {
        let scratch = Scratch::new(&format!("bound-{ended}"), 3, "");
        let mut state = PaneState::default();
        let mut tries: Vec<i64> = Vec::new();
        for now in (T0..T0 + 15 * HOUR).step_by(60) {
            let rows = scratch.journal();
            let mut seen = Observation {
                limit_probed: limit_probe_in(&rows, seat),
                start: Some(START.to_owned()),
                ..row(now)
            };
            probe_history(&rows, seat, &mut state, &mut seen);
            let booked = account(&state, &seen, &Knobs::default());
            state = booked.next;
            for _ in 0..probes(&booked.effects) {
                scratch.deliver(&seen, &mut state);
                tries.push((now - T0) / MINUTE);
                if tries.len() == ended {
                    state = PaneState::default();
                }
            }
        }
        assert!(tries.len() > 3, "tried again after {ended}: {tries:?}");
        assert!(
            tries.windows(4).all(|four| four[3] - four[0] >= 6 * 60),
            "at most three in six hours, a new watchdog after {ended}: {tries:?}"
        );
    }
}
