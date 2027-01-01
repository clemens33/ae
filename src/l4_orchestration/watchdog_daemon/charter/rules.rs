//! The orchestrator seat's owner-rules update: one turn that hands a running
//! seat the owner's standing rules when the owner rules file no longer matches
//! what the seat's launch holds. It reuses the charter step's seat proof,
//! admission gates, delivery and typed receipt, and keeps its own stamp rows
//! (`rules.<slot>`, `rules_launch.<slot>` and `rules_pending.<slot>`).

use super::{
    Cycle, Journal, Orchestrator, Receipt, SLOT, Sight, Turn, Write, admits, behind, late_compose,
    tmux,
};
use crate::owner_rules::{self, Rules};
use std::path::Path;

impl Cycle<'_> {
    /// Hand the orchestrator seat the owner's changed standing rules once per
    /// change: when the seat is proved and holds the current charter, its
    /// launch holds other rules than the file holds now, the seat [`admits`]
    /// the turn and the file is readable (a refused file sends nothing and the
    /// seat keeps what it holds). The
    /// claim, the late gate and the settlement are the charter step's: a claim
    /// is taken under the meta lock before the first key, only a refusal the
    /// delivery proves came before any paste drops it, a landed turn becomes
    /// the stamp, and anything else keeps it, so the same rules are never sent
    /// twice to one launch. Returns whether a turn was attempted. A `settling`
    /// cycle attempts nothing.
    ///
    /// # Errors
    ///
    /// Only a failure to write `err`.
    pub(in super::super) fn rules_update(
        &self,
        observed: &[tmux::WatchPane],
        settling: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        if settling {
            return Ok(false);
        }
        let Some(orchestrator) = self.charter_seat(observed) else {
            return Ok(false);
        };
        let seat = &orchestrator.seat;
        let Some(root) = crate::doors::state_root(crate::shape::current()) else {
            return Ok(false);
        };
        let rules = owner_rules::read(&root);
        let wanted = rules.fingerprint();
        // The cheap half first: no pane capture and no lock while the seat
        // holds what the file holds.
        let Ok(meta) = crate::meta::read_bytes(self.meta_dir) else {
            return Ok(false);
        };
        if !crate::meta::rules_owed(&meta, SLOT, &seat.launch, &wanted) {
            let claim = format!("{}:{wanted}", seat.launch);
            if crate::meta::sole_value(&meta, &format!("rules_pending.{SLOT}"))
                == Some(claim.as_bytes())
                && let Some(text) = owner_rules::update_turn(
                    crate::shape::VERSION,
                    &owner_rules::path(&root),
                    &rules,
                )
                && super::super::recovery::submitted(
                    self.meta_dir,
                    crate::watchdog::RULES_UPDATE_ACTION,
                    (seat.slot, &seat.launch),
                    &text,
                )
                && let Err(why) = settle(self.meta_dir, &seat.launch, &wanted, Receipt::Landed)
            {
                writeln!(
                    err,
                    "ae: watchdog: could not settle the resubmitted rules update ({}); will retry settlement",
                    why.cause()
                )?;
            }
            return Ok(false);
        }
        if self.helper.asks(SLOT) {
            return Ok(false);
        }
        let sight = super::Live {
            meta_dir: self.meta_dir,
            session: self.session,
            server: self.server,
            seat,
            tool: crate::tool::ToolKind::from_binary_name(
                self.agent_bin(SLOT).as_deref().unwrap_or_default(),
            ),
        };
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        attempt(
            &journal,
            &orchestrator,
            &sight,
            &owner_rules::path(&root),
            || owner_rules::read(&root),
            |reference, compose, err| {
                self.deliver_turn(
                    seat,
                    crate::watchdog::RULES_UPDATE_ACTION,
                    reference,
                    compose,
                    err,
                )
            },
            err,
        )
    }
}

/// What the cycle's journal says of a rules attempt, by its typed receipt.
const fn summary(receipt: Receipt) -> &'static str {
    match receipt {
        Receipt::Landed => "rules update delivered",
        Receipt::BeforeSubmit => "rules update refused before submit; a later cycle retries",
        Receipt::Unconfirmed => "rules update unconfirmed; not sent again for these rules",
    }
}

/// Settle the claim of `wanted` for launch `launch` by `receipt`: a landed turn
/// becomes the stamp, a refusal before submit drops the claim, and an
/// unconfirmed turn keeps it, so no cycle sends those rules to that launch
/// again.
fn settle(
    meta_dir: &Path,
    launch: &str,
    wanted: &str,
    receipt: Receipt,
) -> Result<(), crate::meta::RewriteError> {
    match receipt {
        Receipt::Landed => crate::meta::set_rules(meta_dir, SLOT, launch, wanted).map(|_| ()),
        Receipt::BeforeSubmit => {
            crate::meta::release_rules(meta_dir, SLOT, launch, wanted).map(|_| ())
        }
        Receipt::Unconfirmed => Ok(()),
    }
}

/// One rules attempt for `orchestrator`, whose launch may hold other rules
/// than the file at `path` holds. `read` reads that file. The seat must hold the
/// current charter, since a seat behind it gets the charter update first, and
/// the file must be readable: a refused file sends nothing. The seat must
/// [`admits`] the turn at this early read. Then the claim is taken, and
/// `deliver` composes the turn through a closure that reads `sight` and the
/// file again (the late gate): a seat that turned busy or changed its
/// declaration, or a file that changed, was removed or turned refused in
/// between gets nothing pasted, and the refusal before submit releases its
/// claim for a later cycle, which sends the file as it is then. The receipt
/// settles the claim and is journaled. Returns whether a turn was attempted.
fn attempt<W: Write>(
    journal: &Journal<'_>,
    orchestrator: &Orchestrator,
    sight: &impl Sight,
    path: &Path,
    read: impl Fn() -> Rules,
    deliver: impl FnOnce(&str, &dyn Fn() -> Option<String>, &mut W) -> crate::error::Result<Receipt>,
    err: &mut W,
) -> crate::error::Result<bool> {
    let seat = &orchestrator.seat;
    if behind(orchestrator.running) {
        return Ok(false);
    }
    let rules = read();
    let Some(text) = owner_rules::update_turn(crate::shape::VERSION, path, &rules) else {
        return Ok(false);
    };
    if !admits(sight, Turn::Rules) {
        return Ok(false);
    }
    let wanted = rules.fingerprint();
    match crate::meta::claim_rules(journal.meta_dir, SLOT, &seat.launch, &wanted) {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(why) => {
            writeln!(
                err,
                "ae: watchdog: could not claim the orchestrator rules update ({}) — not sent",
                why.cause()
            )?;
            return Ok(false);
        }
    }
    let reference = format!(
        "rules-{}-{}",
        crate::time::Timestamp::now().epoch(),
        seat.launch
    );
    let compose = || {
        if read() == rules {
            late_compose(sight, Turn::Rules, &text)
        } else {
            None
        }
    };
    let receipt = deliver(&reference, &compose, err)?;
    if let Err(why) = settle(journal.meta_dir, &seat.launch, &wanted, receipt) {
        writeln!(
            err,
            "ae: watchdog: {}, but its claim could not be settled ({}); it is not sent again",
            summary(receipt),
            why.cause()
        )?;
    }
    journal.record_routed(
        crate::watchdog::RULES_UPDATE_ACTION,
        (&seat.agent, seat.slot),
        &reference,
        summary(receipt),
        err,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::Frame;
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/ae-rules-turn-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch dir");
        std::fs::write(dir.join("meta"), "session=orch\nlaunch_id.main=tok\n")
            .expect("a seat meta");
        dir
    }

    fn meta(dir: &Path) -> String {
        String::from_utf8(crate::meta::read_bytes(dir).expect("the seat meta"))
            .expect("a UTF-8 seat meta")
    }

    fn seat() -> Orchestrator {
        Orchestrator {
            seat: super::super::Seat {
                slot: SLOT,
                agent: "lead".to_owned(),
                pane: "%1".to_owned(),
                launch: "tok".to_owned(),
                session_id: String::new(),
            },
            running: crate::config::SEAT_CHARTER_VERSION,
            claimed: false,
            overlay: PathBuf::from("/unused"),
        }
    }

    /// A sight whose first read of each half is `early` and every later read
    /// `late`.
    struct Scripted {
        early: (Option<&'static str>, Frame),
        late: (Option<&'static str>, Frame),
        declared: std::cell::Cell<u32>,
        frames: std::cell::Cell<u32>,
    }

    impl Scripted {
        fn new(early: (Option<&'static str>, Frame), late: (Option<&'static str>, Frame)) -> Self {
            Self {
                early,
                late,
                declared: std::cell::Cell::new(0),
                frames: std::cell::Cell::new(0),
            }
        }

        fn idle() -> Self {
            let idle = (Some("done"), Frame::Idle);
            Self::new(idle, idle)
        }
    }

    impl Sight for Scripted {
        fn declared(&self) -> Option<String> {
            let read = self.declared.replace(self.declared.get() + 1);
            let (declared, _) = if read == 0 { self.early } else { self.late };
            declared.map(str::to_owned)
        }

        fn frame(&self) -> Frame {
            let read = self.frames.replace(self.frames.get() + 1);
            if read == 0 { self.early.1 } else { self.late.1 }
        }
    }

    const PATH: &str = "/state/orchestrator-rules.md";

    /// One attempt whose delivery ends with `receipt` when the late compose
    /// returns text, and as a refusal before any paste when it returns none.
    fn attempt_with(
        dir: &Path,
        sight: &impl Sight,
        rules: &Rules,
        receipt: Receipt,
    ) -> (bool, Option<String>) {
        attempt_reading(dir, sight, || rules.clone(), receipt)
    }

    /// The same, for a file whose content `read` says at each read.
    fn attempt_reading(
        dir: &Path,
        sight: &impl Sight,
        read: impl Fn() -> Rules,
        receipt: Receipt,
    ) -> (bool, Option<String>) {
        let journal = Journal {
            meta_dir: dir,
            session: "orch",
        };
        let mut pasted = None;
        let attempted = attempt(
            &journal,
            &seat(),
            sight,
            Path::new(PATH),
            read,
            |_, compose, _| {
                pasted = compose();
                Ok(if pasted.is_some() {
                    receipt
                } else {
                    Receipt::of(None)
                })
            },
            &mut Vec::new(),
        )
        .expect("the attempt writes its diagnostics");
        (attempted, pasted)
    }

    fn summaries(dir: &Path) -> Vec<String> {
        super::super::super::read_events(dir)
            .into_iter()
            .filter(|event| event.action == crate::watchdog::RULES_UPDATE_ACTION)
            .filter_map(|event| event.summary)
            .collect()
    }

    fn rules(text: &str) -> Rules {
        Rules::Held(text.to_owned())
    }

    #[test]
    fn a_landed_turn_carries_the_block_stamps_the_launch_and_is_not_repeated() {
        let dir = scratch("landed");
        let held = rules("Keep it short.");
        let (attempted, pasted) = attempt_with(&dir, &Scripted::idle(), &held, Receipt::Landed);
        assert!(attempted);
        let text = pasted.expect("the turn was pasted");
        assert!(text.starts_with("RULES UPDATE (ae "), "{text}");
        assert!(
            text.contains(&format!(
                "OWNER STANDING RULES (from {PATH}) — 14 bytes:\nKeep it short.\n"
            )),
            "{text}"
        );
        let after = meta(&dir);
        assert!(
            after.contains(&format!("rules.main={}\n", held.fingerprint())),
            "{after}"
        );
        assert!(after.contains("rules_launch.main=tok\n"), "{after}");
        assert!(!after.contains("rules_pending.main="), "{after}");
        assert_eq!(summaries(&dir), [summary(Receipt::Landed)]);
        // The same bytes are not owed again; other bytes are.
        let (again, _) = attempt_with(&dir, &Scripted::idle(), &held, Receipt::Landed);
        assert!(!again, "the launch holds these bytes");
        let (changed, pasted) = attempt_with(
            &dir,
            &Scripted::idle(),
            &rules("Keep it long."),
            Receipt::Landed,
        );
        assert!(changed && pasted.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_removed_file_tells_the_seat_its_rules_no_longer_apply_once() {
        let dir = scratch("removed");
        let (_, _) = attempt_with(&dir, &Scripted::idle(), &rules("Rule."), Receipt::Landed);
        let (attempted, pasted) =
            attempt_with(&dir, &Scripted::idle(), &Rules::None, Receipt::Landed);
        assert!(attempted);
        let text = pasted.expect("the removal was pasted");
        assert!(
            text.contains("no longer apply") && !text.contains("Rule."),
            "{text}"
        );
        assert!(meta(&dir).contains("rules.main=-\n"));
        let (again, _) = attempt_with(&dir, &Scripted::idle(), &Rules::None, Receipt::Landed);
        assert!(!again, "no repeat after removal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_file_and_a_seat_the_early_read_does_not_admit_are_never_claimed() {
        let refused = Rules::Refused("it is a symlink".to_owned());
        let idle = (Some("done"), Frame::Idle);
        for (tag, sight, rules) in [
            ("refused", Scripted::idle(), refused),
            (
                "held",
                Scripted::new((Some("done"), Frame::Held), idle),
                rules("Rule."),
            ),
            (
                "working",
                Scripted::new((Some("working"), Frame::Idle), idle),
                rules("Rule."),
            ),
            (
                "undeclared",
                Scripted::new((None, Frame::Idle), idle),
                rules("Rule."),
            ),
        ] {
            let dir = scratch(tag);
            let journal = Journal {
                meta_dir: &dir,
                session: "orch",
            };
            let attempted = attempt(
                &journal,
                &seat(),
                &sight,
                Path::new(PATH),
                || rules.clone(),
                |_, _, _| panic!("{tag} reached the delivery"),
                &mut Vec::new(),
            )
            .expect("no diagnostics");
            assert!(!attempted, "{tag}");
            assert!(!meta(&dir).contains("rules_pending.main="), "{tag}");
            assert!(summaries(&dir).is_empty(), "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_seat_that_turns_busy_after_the_early_read_gets_nothing_pasted_and_is_tried_again() {
        let dir = scratch("late");
        let busy = Scripted::new((Some("done"), Frame::Idle), (Some("done"), Frame::Held));
        let (attempted, pasted) = attempt_with(&dir, &busy, &rules("Rule."), Receipt::Landed);
        assert!(attempted);
        assert_eq!(pasted, None, "the late gate composes nothing");
        let after = meta(&dir);
        assert!(!after.contains("rules_pending.main="), "{after}");
        assert!(!after.contains("rules.main="), "{after}");
        assert_eq!(summaries(&dir), [summary(Receipt::BeforeSubmit)]);
        let (again, pasted) =
            attempt_with(&dir, &Scripted::idle(), &rules("Rule."), Receipt::Landed);
        assert!(again && pasted.is_some(), "a later idle cycle delivers");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_changes_while_the_delivery_waits_pastes_nothing_and_is_sent_as_it_is_later() {
        let first_then = |later: Rules| {
            let reads = std::cell::Cell::new(0_u32);
            move || {
                if reads.replace(reads.get() + 1) == 0 {
                    rules("Rule A.")
                } else {
                    later.clone()
                }
            }
        };
        for (tag, later) in [
            ("changed", rules("Rule B.")),
            ("removed", Rules::None),
            ("refused", Rules::Refused("it is a symlink".to_owned())),
        ] {
            let dir = scratch(tag);
            let (attempted, pasted) =
                attempt_reading(&dir, &Scripted::idle(), first_then(later), Receipt::Landed);
            assert!(attempted, "{tag}");
            assert_eq!(pasted, None, "{tag}: the stale rules were not pasted");
            let after = meta(&dir);
            assert!(!after.contains("rules_pending.main="), "{tag}: {after}");
            assert!(!after.contains("rules.main="), "{tag}: {after}");
            assert_eq!(summaries(&dir), [summary(Receipt::BeforeSubmit)], "{tag}");
            // The next cycle reads the file as it is then.
            let (again, pasted) =
                attempt_with(&dir, &Scripted::idle(), &rules("Rule B."), Receipt::Landed);
            let text = pasted.expect("the later cycle delivers");
            assert!(
                again && text.contains("Rule B.") && !text.contains("Rule A."),
                "{tag}: {text}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_seat_behind_the_current_charter_is_sent_no_rules_update() {
        let dir = scratch("behind");
        let journal = Journal {
            meta_dir: &dir,
            session: "orch",
        };
        let mut old = seat();
        old.running = crate::config::SEAT_CHARTER_VERSION - 1;
        let attempted = attempt(
            &journal,
            &old,
            &Scripted::idle(),
            Path::new(PATH),
            || rules("Rule."),
            |_, _, _| panic!("a seat behind the charter reached the delivery"),
            &mut Vec::new(),
        )
        .expect("no diagnostics");
        assert!(!attempted);
        assert!(!meta(&dir).contains("rules_pending.main="));
        assert!(summaries(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unconfirmed_turn_keeps_its_claim_so_the_same_rules_are_not_sent_again() {
        let dir = scratch("unconfirmed");
        let held = rules("Rule.");
        let (attempted, _) = attempt_with(&dir, &Scripted::idle(), &held, Receipt::Unconfirmed);
        assert!(attempted);
        let after = meta(&dir);
        assert!(
            after.contains(&format!("rules_pending.main=tok:{}\n", held.fingerprint())),
            "{after}"
        );
        assert!(!after.contains("rules.main="), "{after}");
        assert_eq!(summaries(&dir), [summary(Receipt::Unconfirmed)]);
        let (again, _) = attempt_with(&dir, &Scripted::idle(), &held, Receipt::Landed);
        assert!(
            !again,
            "the kept claim refuses a second turn of these bytes"
        );
        let (changed, pasted) = attempt_with(
            &dir,
            &Scripted::idle(),
            &rules("Other rule."),
            Receipt::Landed,
        );
        assert!(changed && pasted.is_some(), "other bytes are a new claim");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_restored_after_an_unconfirmed_turn_gets_one_corrective_turn() {
        let dir = scratch("restored");
        let (first, _) = attempt_with(&dir, &Scripted::idle(), &rules("Rule A."), Receipt::Landed);
        assert!(first);
        // The turn of B may have been pasted: the seat may follow B now.
        let (_, _) = attempt_with(
            &dir,
            &Scripted::idle(),
            &rules("Rule B."),
            Receipt::Unconfirmed,
        );
        // The owner restores A, which the stamp still names.
        let (corrective, pasted) =
            attempt_with(&dir, &Scripted::idle(), &rules("Rule A."), Receipt::Landed);
        assert!(
            corrective,
            "the stamped bytes are owed after an unconfirmed turn"
        );
        let text = pasted.expect("the corrective turn was pasted");
        assert!(
            text.contains("Rule A.") && !text.contains("Rule B."),
            "{text}"
        );
        let after = meta(&dir);
        assert!(
            after.contains(&format!("rules.main={}\n", rules("Rule A.").fingerprint())),
            "{after}"
        );
        assert!(!after.contains("rules_pending.main="), "{after}");
        let (again, _) = attempt_with(&dir, &Scripted::idle(), &rules("Rule A."), Receipt::Landed);
        assert!(!again, "the corrective turn is sent once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_three_receipts_say_three_different_things() {
        let said = [
            summary(Receipt::Landed),
            summary(Receipt::BeforeSubmit),
            summary(Receipt::Unconfirmed),
        ];
        assert!(said[0].contains("delivered"));
        assert!(said[1].contains("later cycle retries"));
        assert!(said[2].contains("not sent again"));
        assert!(said.iter().all(|line| line.starts_with("rules update")));
    }
}
