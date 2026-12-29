//! The debt step: every cycle judges the instructions of each live seat and
//! remembers in `policy_due.<slot>` since when ae cannot show them current. It
//! sends nothing and proves nothing; `ae list`, `ae brief` and the fleet
//! overview read the first sight it keeps.

use super::{Cycle, NON_AGENT_PANES, Path, Write, descendancy_of, procs, tmux};
use crate::policy::files::{self, OnDisk};
use crate::policy::{Class, DUE_PREFIX, Due};

/// What one cycle owes the debt file of a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Write(Due),
    Remove,
}

impl Cycle<'_> {
    /// Judge each live seat of this session by the one reading `ae list` uses
    /// ([`crate::run::instructions::observe`]) and keep its debt file true: also
    /// in a settling cycle, because nothing is delivered. The proved
    /// orchestrator seat is its charter step's. A pane whose tool is positively
    /// gone holds no instructions and changes nothing.
    ///
    /// # Errors
    ///
    /// Only a failure to write `err`.
    pub(super) fn instructions_debt(
        &self,
        observed: &[tmux::WatchPane],
        table: Option<&[procs::Proc]>,
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let Ok(meta) = crate::meta::read_bytes(self.meta_dir) else {
            return Ok(());
        };
        let mut seats: Vec<(&str, Option<u32>, OnDisk)> = Vec::new();
        for pane in observed {
            let agent = pane.agent.as_deref().unwrap_or_default();
            let Some(slot) = pane.slot.as_deref().filter(|slot| !slot.is_empty()) else {
                continue;
            };
            let bin = self.agent_bin(slot);
            let descendancy = descendancy_of(table, pane.pane_pid, bin.as_deref());
            if NON_AGENT_PANES.contains(&agent)
                || crate::watchdog::classify_dead(&pane.current_command, descendancy)
                || seats.iter().any(|(held, ..)| *held == slot)
                || crate::run::instructions::is_charter_seat(self.meta_dir, slot)
            {
                continue;
            }
            let held = files::read_proof(self.meta_dir, slot);
            seats.push((slot, pane.pane_pid, held));
        }
        let starts = crate::run::instructions::starts(seats.iter().map(|(.., held)| held));
        let mut steps = Vec::new();
        for (slot, pane, held) in &seats {
            let Some(seen) = crate::run::instructions::observe(
                self.meta_dir,
                &meta,
                (slot, *pane),
                held,
                starts.as_ref(),
            ) else {
                continue;
            };
            let class = seen.verdict.class();
            if step(self.meta_dir, &meta, slot, class, now).is_some() {
                steps.push((*slot, held, class));
            }
        }
        if steps.is_empty() && orphans(self.meta_dir, &meta).is_empty() {
            return Ok(());
        }
        let _held = match crate::meta::lock(self.meta_dir) {
            Ok(held) => held,
            Err(why) => {
                writeln!(
                    err,
                    "ae: watchdog: could not record the instruction debts ({why}); a later cycle retries"
                )?;
                return Ok(());
            }
        };
        // Every writer of a proof and of the seat's rows needs this hold, so a
        // look that still stands here stands until the debt is written.
        let meta_now = crate::meta::read_bytes(self.meta_dir).unwrap_or_else(|_| meta.clone());
        let left = orphans(self.meta_dir, &meta_now)
            .into_iter()
            .map(|slot| (slot, Step::Remove));
        let seen = steps
            .into_iter()
            .filter(|(slot, held, _)| {
                crate::run::instructions::still(self.meta_dir, &meta, slot, held)
            })
            // Decided again on the debt of now: another watchdog may have
            // written the first sight since.
            .filter_map(|(slot, _, class)| {
                Some((
                    slot.to_owned(),
                    step(self.meta_dir, &meta, slot, class, now)?,
                ))
            });
        for (slot, step) in left.chain(seen) {
            if let Err(why) = apply(self.meta_dir, &slot, &step) {
                writeln!(
                    err,
                    "ae: watchdog: could not record {DUE_PREFIX}{slot} ({why}); a later cycle retries"
                )?;
            }
        }
        Ok(())
    }
}

/// What the debt file of `slot` needs after a look that found `class`; `None`
/// when it already says so, or when the meta names no seat a debt could be for.
fn step(dir: &Path, meta: &[u8], slot: &str, class: Option<Class>, now: i64) -> Option<Step> {
    let held = files::read_due(dir, slot, now);
    match class {
        None => (held != files::DueOnDisk::Absent).then_some(Step::Remove),
        Some(class) => {
            let seat = crate::meta::sole_value(meta, &format!("seat.{slot}"))
                .and_then(|seat| std::str::from_utf8(seat).ok())
                .filter(|seat| !seat.is_empty())?;
            let session = crate::meta::session_id_of(meta);
            if session.is_empty() {
                return None;
            }
            let held = held.due();
            let due = Due::seen(held.clone(), &session, seat, class, now);
            (held.as_ref() != Some(&due)).then_some(Step::Write(due))
        }
    }
}

/// The slots with a debt file that left the roster.
fn orphans(dir: &Path, meta: &[u8]) -> Vec<String> {
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(meta));
    files::due_slots(dir)
        .into_iter()
        .filter(|slot| !parsed.roster().iter().any(|seat| seat.slot == *slot))
        .collect()
}

fn apply(dir: &Path, slot: &str, step: &Step) -> std::io::Result<()> {
    let path = files::due_path(dir, slot);
    match step {
        Step::Write(due) => crate::meta::publish_beside(dir, &path, due.render().as_bytes()),
        Step::Remove => {
            let (real, _publication) = crate::store::binding::local(dir)?;
            match std::fs::remove_file(files::due_path(&real, slot)) {
                Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "each case owns a private session directory"
)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const OTHER: &str = "11111111-2222-4333-8444-666666666666";
    const META: &[u8] = b"session_id=11111111-2222-4333-8444-555555555555\nseat.main=lead\nprofile.main=p\nseat.worker.0=colead\nprofile.worker.0=p\n";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-debt-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a session directory");
            Self(dir)
        }

        /// One look at `main` through the step's own functions; returns the
        /// debt it leaves.
        fn sees(&self, meta: &[u8], class: Option<Class>, now: i64) -> Option<Due> {
            if let Some(step) = step(&self.0, meta, "main", class, now) {
                apply(&self.0, "main", &step).expect("the step is applied");
            }
            files::read_due(&self.0, "main", now).due()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_debt_keeps_its_first_sight_until_the_seat_is_current() {
        let dir = Scratch::new("age");
        let since = |due: Option<Due>| due.map(|due| (due.since, due.class));
        let first = since(dir.sees(META, Some(Class::Unproved), 100));
        assert_eq!(first, Some((100, Class::Unproved)));
        assert_eq!(step(&dir.0, META, "main", Some(Class::Unproved), 200), None);
        for (now, class) in [(200, Class::Unknown), (300, Class::Stale)] {
            assert_eq!(since(dir.sees(META, Some(class), now)), Some((100, class)));
        }
        assert_eq!(dir.sees(META, None, 400), None);
        assert!(!files::due_path(&dir.0, "main").exists());
        assert_eq!(step(&dir.0, META, "main", None, 500), None);
        let again = since(dir.sees(META, Some(Class::Stale), 600));
        assert_eq!(again, Some((600, Class::Stale)));
    }

    #[test]
    fn another_seat_a_damaged_and_a_future_debt_start_now() {
        let dir = Scratch::new("reset");
        dir.sees(META, Some(Class::Stale), 100);
        let renamed = String::from_utf8_lossy(META).replace("seat.main=lead", "seat.main=boss");
        let due = dir.sees(renamed.as_bytes(), Some(Class::Stale), 200);
        assert_eq!(
            due.map(|due| (due.seat, due.since)),
            Some(("boss".to_owned(), 200))
        );
        let moved = renamed.replace("11111111-2222-4333-8444-555555555555", OTHER);
        let due = dir.sees(moved.as_bytes(), Some(Class::Stale), 300);
        assert_eq!(due.map(|due| due.since), Some(300));
        for text in [
            "class=stale\n".to_owned(),
            Due::seen(None, OTHER, "boss", Class::Stale, 9_000).render(),
        ] {
            fs::write(files::due_path(&dir.0, "main"), text).expect("a bad debt");
            let due = dir.sees(moved.as_bytes(), Some(Class::Stale), 400);
            assert_eq!(due.map(|due| due.since), Some(400));
        }
    }

    #[test]
    fn a_debt_that_is_already_gone_is_removed_and_one_that_cannot_go_is_told() {
        let dir = Scratch::new("remove");
        assert!(apply(&dir.0, "main", &Step::Remove).is_ok());
        let path = files::due_path(&dir.0, "main");
        fs::create_dir(&path).expect("a directory in its place");
        assert!(apply(&dir.0, "main", &Step::Remove).is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn a_debt_leaves_with_its_seat_and_with_nothing_else() {
        let dir = Scratch::new("orphan");
        for name in [
            "policy_due.main",
            "policy_due.spawned.4",
            "policy.spawned.4",
            "policy_due.not-a-slot",
        ] {
            fs::write(dir.0.join(name), "").expect("a file");
        }
        assert_eq!(orphans(&dir.0, META), ["spawned.4"]);
        assert!(orphans(Path::new("/nonexistent/ae-debt"), META).is_empty());
    }

    /// Whether one whole look at the pane of `main` leaves a debt: `meta` is the
    /// session's, `agent` the pane's name and `command` its foreground. The
    /// process table shows the seat's tool in the pane only when `runs`.
    fn owes(tag: &str, meta: &str, (agent, command, runs): (&str, &str, bool)) -> bool {
        let dir = Scratch::new(tag);
        fs::write(dir.0.join("meta"), meta).expect("a meta");
        let helper = super::super::SendHelper::for_session(&dir.0);
        let server = crate::inventory::ServerId::Ambient;
        let cycle = Cycle {
            knobs: super::super::Knobs::default(),
            meta_dir: &dir.0,
            helper: &helper,
            server: &server,
            session: "S",
            goal: None,
            roster: crate::meta::Meta::parse(meta).roster().to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: false,
            launch_ids: Vec::new(),
            started: None,
            settled: None,
        };
        let pane = tmux::WatchPane {
            pane_id: "%1".to_owned(),
            slot: Some("main".to_owned()),
            agent: Some(agent.to_owned()),
            current_command: command.to_owned(),
            pane_pid: Some(10),
            observed: String::new(),
            window: None,
        };
        let process = |pid, ppid, comm: &str| procs::Proc {
            pid,
            ppid,
            comm: comm.to_owned(),
        };
        let mut table = vec![process(1, 0, "init"), process(10, 1, "zsh")];
        if runs {
            table.push(process(11, 10, "claude"));
        }
        let mut err = Vec::new();
        cycle
            .instructions_debt(&[pane], Some(&table), 100, &mut err)
            .expect("a sink");
        assert_eq!(String::from_utf8(err).expect("text"), "", "{tag}");
        files::due_path(&dir.0, "main").exists()
    }

    /// A seat without a proof owes one, so each pane that leaves no debt here
    /// was passed over and not judged.
    #[test]
    fn only_the_pane_of_a_seat_that_runs_and_that_no_charter_step_owns_is_judged() {
        let seat = format!("{}agent_bin.main=claude\n", String::from_utf8_lossy(META));
        let running = ("lead", "claude", true);
        assert!(owes("running", &seat, running));
        assert!(
            owes("shell", &seat, ("lead", "zsh", true)),
            "a tool below a shell"
        );
        assert!(
            !owes("dead", &seat, ("lead", "zsh", false)),
            "the tool is gone"
        );
        assert!(!owes("service", &seat, ("_watchdog", "claude", true)));

        let root = crate::doors::state_root(crate::shape::current()).expect("a state root");
        for (tag, home, judged) in [
            ("charter", root.as_path(), false),
            ("foreign", Path::new("/nonexistent/ae-debt"), true),
        ] {
            let overlay = home.join(crate::meta::SEAT_CONFIG_FILE);
            let meta = format!(
                "{seat}meta_agent=true\n{}={}\n",
                crate::config::LOCAL_CONFIG_KEY,
                overlay.display()
            );
            assert_eq!(owes(tag, &meta, running), judged, "{tag}");
        }
    }
}
