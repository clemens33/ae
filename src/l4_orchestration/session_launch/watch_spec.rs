use super::{TrustBudget, WatchRead, Watched, classify, watched, watches};
use crate::autotrust::InWait;
use crate::tool::ToolKind;
use std::time::{Duration, Instant};

/// PINS (contract.md:337, "a FRESH session launch watches each seat that
/// gets no launch turn and whose tool measured a trust block"; `auto_trust`
/// off answers nothing): resuming skips, `auto_trust` off skips, and a
/// non-matching seat (no pane, no measured trust block, its own launch turn)
/// is ignored. Each case flips ONE condition of a watched seat.
#[test]
fn a_launch_watches_only_fresh_turnless_trust_capable_seats_with_auto_trust_on() {
    let fresh = (false, true);
    assert!(watches(fresh, "%1", ToolKind::Claude, false));
    assert!(watches(fresh, "%1", ToolKind::Codex, false));
    assert!(watches(fresh, "%1", ToolKind::Agy, false));
    for (launch, pane, tool, turn, why) in [
        (
            (true, true),
            "%1",
            ToolKind::Claude,
            false,
            "a resumed launch",
        ),
        (
            (false, false),
            "%1",
            ToolKind::Claude,
            false,
            "auto_trust off",
        ),
        (
            (true, false),
            "%1",
            ToolKind::Claude,
            false,
            "resumed and off",
        ),
        (
            fresh,
            "",
            ToolKind::Claude,
            false,
            "a preserved row with no pane",
        ),
        (
            fresh,
            "%1",
            ToolKind::Gemini,
            false,
            "a tool with no trust block",
        ),
        (
            fresh,
            "%1",
            ToolKind::Claude,
            true,
            "a seat with its own launch turn",
        ),
    ] {
        assert!(!watches(launch, pane, tool, turn), "{why}");
    }
}

/// The reads in vain one launch grants all its seats together. At normal speed
/// a read waits one second, so this is the 15 s that a launch watched before.
const READS: usize = 15;

/// PINS (#346, the patience of a launch is a number of reads): a slow machine
/// makes each read longer and takes none of them away. At six seconds a read
/// the old 15 s were gone after the third.
#[test]
fn a_launch_spends_reads_in_vain_and_not_the_seconds_they_took() {
    let mut now = Instant::now();
    let budget = TrustBudget::start(now);
    for spent in 0..READS {
        assert!(budget.open(now), "after {spent} reads in vain one is left");
        budget.waited();
        now += Duration::from_secs(6);
    }
    assert!(!budget.open(now), "the last read in vain was the 15th");
}

/// PINS (#346, the wall clock is only a guard against a hang): it ends a watch
/// 120 s after the launch began it, also with reads left, and not earlier.
/// Fixed instants, no sleep.
#[test]
fn the_wall_clock_ends_a_launchs_watch_only_at_the_hang_guard() {
    let start = Instant::now();
    let budget = TrustBudget::start(start);
    for passed in [
        Duration::ZERO,
        Duration::from_secs(15),
        Duration::from_mins(1),
        Duration::from_millis(119_999),
    ] {
        assert!(budget.open(start + passed), "{passed:?} in");
    }
    let guard = Duration::from_mins(2);
    assert!(!budget.open(start + guard), "AT the guard no read starts");
    assert!(!budget.open(start + guard + Duration::from_secs(1)));
}

/// One seat's watch under the launch's `budget`, charged as the launch charges
/// it: only a read that waited for a composer in vain. How the watch ended and
/// how many reads it started.
fn seat(budget: &TrustBudget, now: Instant, reads: &[WatchRead]) -> (Watched, usize) {
    let mut queue = reads.iter().cloned();
    let started = std::cell::Cell::new(0);
    let end = watched(
        || {
            started.set(started.get() + 1);
            let read = queue.next().unwrap_or(WatchRead::Nothing);
            if read != WatchRead::Ready {
                budget.waited();
            }
            read
        },
        || budget.open(now),
    );
    (end, started.get())
}

/// PINS (#346, ONE budget for the whole launch): the seats share it, in turn. A
/// seat whose composer already stands and the mere question take nothing from
/// the slow seat behind them, which gets what the seats before it left.
#[test]
fn the_seats_of_a_launch_share_one_budget_and_a_drawn_composer_costs_nothing() {
    use WatchRead::{Nothing, Ready};
    let now = Instant::now();
    let budget = TrustBudget::start(now);
    for _ in 0..READS + 5 {
        assert!(budget.open(now), "asking costs nothing");
        assert_eq!(
            seat(&budget, now, &[Ready]),
            (Watched::Ready, 1),
            "a drawn composer costs nothing"
        );
    }
    let slow = [Nothing, Nothing, Nothing, Nothing, Ready];
    assert_eq!(seat(&budget, now, &slow), (Watched::Ready, 5));
    assert_eq!(
        seat(&budget, now, &[]),
        (Watched::Deadline, READS - 4),
        "four reads are spent, the next seat gets the others"
    );
    assert_eq!(seat(&budget, now, &[]), (Watched::Deadline, 0));
}

/// PINS (contract.md:337, "a MEASURED folder-trust block ... matched whole"
/// is the one exception; "Any other frame ... the prompt is named as
/// today"): the trust guard refuses an unproven block. Only a frame read as
/// a whole measured block reaches the in-wait answerer, which then proves
/// the folder itself (`autotrust::prove`); any other prompt is left to be
/// named and is never answered; no prompt is nothing yet.
#[test]
fn only_a_trust_block_reaches_the_in_wait_answer() {
    let prompt = |trust: bool| crate::watchdog::HumanPrompt {
        kind: crate::watchdog::DialogKind::FolderTrust,
        warnings: Vec::new(),
        question: "Trust this folder?".to_owned(),
        keys: "enter continue · esc back".to_owned(),
        trust: trust.then(|| crate::watchdog::TrustSighting {
            folder: "/tmp/x".to_owned(),
            wrapped: None,
            toward_yes: None,
            variant: crate::watchdog::TrustVariant::Plain,
            block: String::new(),
        }),
        dismiss: false,
        differs: None,
    };
    let asked = std::cell::Cell::new(0);
    let answer = || {
        asked.set(asked.get() + 1);
        InWait::Trusted
    };
    assert_eq!(
        classify(Some(prompt(true)), answer),
        WatchRead::Trust(InWait::Trusted)
    );
    assert_eq!(asked.get(), 1);
    assert_eq!(
        classify(Some(prompt(false)), answer),
        WatchRead::Other("Trust this folder?".to_owned())
    );
    assert_eq!(classify(None, answer), WatchRead::Nothing);
    assert_eq!(asked.get(), 1, "nothing but a trust block is answered");
}

#[test]
fn startup_history_names_a_measured_trust_prompt_without_authorizing_an_answer() {
    let frame = include_str!("../../../tests/fixtures/dialogseat/claude-2.1.330-plain-80x24.txt");
    let screen = frame.lines().skip(10).collect::<Vec<_>>().join("\n");
    let tool = ToolKind::Claude;
    let history = crate::deliver::prompt_read(Some(tool), Some(frame));
    let full =
        super::launch_prompt_read(Some(frame), history.clone(), tool).expect("full visible modal");
    assert!(full.trust.is_some(), "the original rule still answers");
    let clipped =
        super::launch_prompt_read(Some(&screen), history, tool).expect("history explains the hold");
    assert_eq!(clipped.question, full.question);
    assert!(clipped.trust.is_none(), "a history match is report only");
}

/// Run `reads` under a budget of `opens` reads; how it ended and how many
/// reads it took.
fn run(reads: &[WatchRead], opens: usize) -> (Watched, usize) {
    let mut queue = reads.iter().cloned();
    let taken = std::cell::Cell::new(0);
    let mut left = opens;
    let end = watched(
        || {
            taken.set(taken.get() + 1);
            queue.next().unwrap_or(WatchRead::Nothing)
        },
        || {
            let open = left > 0;
            left = left.saturating_sub(1);
            open
        },
    );
    (end, taken.get())
}

/// PINS (the brief: the watch ends at the first ready composer; contract.md
/// :337: an answer tried and stopped tries no more): the first ready
/// composer ends it, as do a landed or stopped answer and another prompt
/// held on two reads. Each ending at the read that decides it.
#[test]
fn a_watch_ends_at_ready_trusted_stop_or_a_held_other_prompt() {
    use WatchRead::{Nothing, Other, Ready, Trust};
    let other = || Other("Pick one?".to_owned());
    for (reads, want) in [
        (vec![Nothing, Ready], (Watched::Ready, 2)),
        (
            vec![Nothing, Trust(InWait::Again), Trust(InWait::Trusted)],
            (Watched::Trusted, 3),
        ),
        (vec![Trust(InWait::Stop), Ready], (Watched::Stopped, 1)),
        (vec![other(), other()], (Watched::Other, 2)),
        (vec![other(), Nothing, other(), Ready], (Watched::Ready, 4)),
        (
            vec![
                other(),
                Other("Another?".to_owned()),
                Other("Another?".to_owned()),
            ],
            (Watched::Other, 3),
        ),
    ] {
        assert_eq!(run(&reads, 10), want, "{reads:?}");
    }
}

/// PINS (contract.md:337, "starts no read past it and never cuts a started
/// answer short"): the budget is asked BEFORE each read, never during one;
/// a watch that never settles stops at it, a not-yet answer retries only
/// inside it, and a spent budget starts no read at all.
#[test]
fn a_watch_never_starts_a_read_past_its_budget() {
    assert_eq!(run(&[], 5), (Watched::Deadline, 5));
    let again = vec![WatchRead::Trust(InWait::Again); 20];
    assert_eq!(run(&again, 3), (Watched::Deadline, 3));
    assert_eq!(run(&[WatchRead::Ready], 0), (Watched::Deadline, 0));
}
