//! `ae board --follow`: the one-shot board, then only what is NEW.
//!
//! One pure state machine, one thin driver. The driver re-locates every
//! selected seat per poll and reads through the ONE door; this module decides,
//! from the held state and the polled lstat facts, whether that read starts at
//! the commit point, starts at zero with a LOUD rescan, or does not happen at
//! all. Identity is (dev, inode) ONLY: a replaced or shrunk transcript is a new
//! generation, never silently deduplicated. No clock, no sleep, no I/O — the
//! unit tests drive the three arms with injected snapshots.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::{Coverage, Observation, Role, SeatSeed, Streamed, read_buffered};
use crate::tool::{BoardStream, ToolKind};

/// The follow's poll cadence: the driver sleeps this between polls.
pub(crate) const POLL_SECS: u64 = 5;

/// One located transcript's identity facts: what follow offsets bind to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Located {
    /// The located file's dev+inode — the WHOLE identity.
    pub(crate) identity: (u64, u64),
    /// The located file's byte length at this poll.
    pub(crate) len: u64,
    /// The located file's mtime, when the OS reports one.
    pub(crate) mtime: Option<SystemTime>,
}

impl Located {
    /// The lstat facts of one located file.
    pub(crate) fn of(metadata: &std::fs::Metadata) -> Self {
        Self {
            identity: super::identity_of(metadata),
            len: metadata.len(),
            mtime: metadata.modified().ok(),
        }
    }
}

/// What one successful locate found: everything a read and its rows need.
pub(crate) struct Loaded {
    /// Row identity of the file: path plus dev+inode.
    pub(crate) file: String,
    /// Which harness wrote it; names its rows.
    pub(crate) source: ToolKind,
    /// The row that located it; picks the reader and the hold.
    pub(crate) stream: BoardStream,
    /// The lstat facts this poll's arms decide on.
    pub(crate) observed: Located,
}

/// One seat's polled snapshot: what the locate found, and — unless the plan
/// held — what the door read. A refusal is a reason, never a silent skip. The
/// passive launch-turn body rides along because the batch's `hidden` filter
/// runs after the reader and the actor alone cannot carry it.
pub(crate) struct Snapshot {
    pub(crate) actor: String,
    pub(crate) located: Result<Loaded, String>,
    pub(crate) streamed: Option<Result<Streamed, &'static str>>,
    pub(crate) passive: Option<String>,
}

/// The bytes this poll must read for a seat, decided BEFORE any read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Same identity, length equal to the commit point, same mtime: no read.
    Hold,
    /// Read from this ABSOLUTE offset: the commit point for an append, zero
    /// for a first sight or a rescan.
    Read(u64),
}

/// The arm ONE rule picks from the held state and this poll's facts.
enum Arm {
    /// This actor was never read: stream from zero, no rescan line.
    First,
    /// Same identity, more bytes: continue from the commit point.
    Append,
    /// A new generation: zero, and say why.
    Rescan(&'static str),
    /// Nothing new.
    Hold,
}

/// The held per-seat state: the identity offsets bind to, the commit point
/// after the last complete line, the mtime last seen, the fingerprint of the
/// raw committed bytes, and whether the window of replies to the human was
/// open there.
#[derive(Debug, Clone, Copy)]
struct Seat {
    identity: (u64, u64),
    mtime: Option<SystemTime>,
    committed: u64,
    fp: Option<u64>,
    window: bool,
}

/// Decide the arm from the held state and this poll's lstat facts. Identity
/// change and shrink are `replaced`; a same-length rewrite is `rewritten`.
fn classify(held: Option<&Seat>, observed: &Located) -> Arm {
    let Some(held) = held else {
        return Arm::First;
    };
    if held.identity != observed.identity || observed.len < held.committed {
        return Arm::Rescan("transcript replaced — rescanned");
    }
    if observed.len == held.committed {
        return match (held.mtime, observed.mtime) {
            (Some(before), Some(now)) if before != now => {
                Arm::Rescan("transcript rewritten — rescanned")
            }
            _ => Arm::Hold,
        };
    }
    Arm::Append
}

/// The follow state machine: one held seat per actor plus the steady coverage
/// reasons already printed for each.
pub struct Follow {
    since: Option<i64>,
    seats: BTreeMap<String, Seat>,
    printed: BTreeMap<String, Vec<String>>,
    /// The UTC day of the last row printed so far: the text divider prints
    /// only when a row moves past it. Seeded from the first pass, held across
    /// polls — the ONE divider memory the follow loop has.
    last_day: Option<String>,
    pub(crate) retry: Vec<super::Row>,
}

impl Follow {
    /// Seed from the first pass: its reads set the offsets the follow
    /// continues from, and its coverage rows are what a later poll must not
    /// repeat. No row prints twice and none is missed. The divider day is the
    /// newest surviving row the first pass printed — `--since` applied, so a
    /// first pass that printed nothing leaves no day behind.
    #[must_use]
    pub fn seeded(seeds: &[SeatSeed], first_pass: &[Coverage], since: Option<i64>) -> Self {
        let mut printed: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for item in first_pass {
            printed
                .entry(item.actor.clone())
                .or_default()
                .push(item.reason.clone());
        }
        let last_day = seeds
            .iter()
            .filter_map(|seed| seed.last_row_ts)
            .filter(|ts| since.is_none_or(|floor| *ts >= floor))
            .max()
            .map(|ts| super::clock_text(ts).0);
        Self {
            since,
            retry: Vec::new(),
            last_day,
            seats: seeds
                .iter()
                .map(|seed| {
                    (
                        seed.actor.clone(),
                        Seat {
                            identity: seed.identity,
                            mtime: seed.mtime,
                            committed: seed.committed,
                            fp: Some(seed.fp),
                            window: seed.window,
                        },
                    )
                })
                .collect(),
            printed,
        }
    }

    /// The bytes this poll reads for one seat — the arm decision, before any
    /// read. `step` re-derives the same arm from the same facts.
    pub(crate) fn plan(&self, actor: &str, observed: &Located) -> Plan {
        match classify(self.seats.get(actor), observed) {
            Arm::Hold => Plan::Hold,
            Arm::Append => Plan::Read(self.seats.get(actor).map_or(0, |seat| seat.committed)),
            Arm::First | Arm::Rescan(_) => Plan::Read(0),
        }
    }

    /// The fingerprint the read from `from` hashes onto: a read from zero
    /// starts the chain, a tail continues the held one.
    pub(crate) fn seed_for(&self, actor: &str, from: u64) -> u64 {
        if from == 0 {
            super::FNV_BASIS
        } else {
            self.fp_for(actor).unwrap_or(super::FNV_BASIS)
        }
    }

    /// The held committed-bytes fingerprint, if a successful read set one.
    pub(crate) fn fp_for(&self, actor: &str) -> Option<u64> {
        self.seats.get(actor).and_then(|seat| seat.fp)
    }

    /// A poll whose read failed: a rescan binds the new generation at zero
    /// so the loud line names it ONCE and the retry streams it from its
    /// start, and the refusal itself stands as steady coverage.
    fn failed(
        &mut self,
        actor: &str,
        loaded: &Loaded,
        arm: &Arm,
        reason: &'static str,
        coverage: &mut Vec<Coverage>,
    ) {
        if let Arm::Rescan(_) = arm {
            self.seats.insert(
                actor.to_owned(),
                Seat {
                    identity: loaded.observed.identity,
                    mtime: loaded.observed.mtime,
                    committed: 0,
                    fp: None,
                    window: false,
                },
            );
        }
        self.steady(actor, vec![reason.to_owned()], coverage);
    }

    /// A touch hold: same file, same length, identical committed bytes — only
    /// the mtime moved, so the seat keeps its commit point and the poll emits
    /// no rows and no gap. The verified bytes still refresh what stands: the
    /// reader's own coverage replaces any resolved read-door doubt. Anything
    /// unverifiable answers false, loud as before.
    fn touch(
        &mut self,
        actor: &str,
        loaded: &Loaded,
        streamed: Option<&Streamed>,
        out: &mut Vec<Coverage>,
    ) -> bool {
        let (Some(held), Some(streamed)) = (self.seats.get(actor).copied(), streamed) else {
            return false;
        };
        if held.identity != loaded.observed.identity
            || loaded.observed.len != held.committed
            || streamed.committed != held.committed
            || held.fp.is_none_or(|fp| fp != streamed.fp)
        {
            return false;
        }
        let (_, seat_coverage) = read_buffered(
            loaded.stream.parser,
            loaded.source,
            streamed,
            actor,
            &loaded.file,
        );
        self.steady(
            actor,
            seat_coverage.into_iter().map(|item| item.reason).collect(),
            out,
        );
        self.seats.insert(
            actor.to_owned(),
            Seat {
                mtime: loaded.observed.mtime,
                ..held
            },
        );
        true
    }

    /// Consume new transcript bytes, hold the fresh offsets and report changed coverage.
    fn read_batch(
        &mut self,
        snapshots: Vec<Snapshot>,
    ) -> (Vec<super::Row>, Vec<super::Row>, Vec<Coverage>) {
        let mut rows = Vec::new();
        let mut coverage = Vec::new();
        let mut hidden = Vec::new();
        for snapshot in snapshots {
            let Snapshot {
                actor,
                located,
                streamed,
                passive,
            } = snapshot;
            let loaded = match located {
                Err(reason) => {
                    self.steady(&actor, vec![reason], &mut coverage);
                    continue;
                }
                Ok(loaded) => loaded,
            };
            let arm = classify(self.seats.get(&actor), &loaded.observed);
            let read = streamed.as_ref().and_then(|read| read.as_ref().ok());
            if matches!(arm, Arm::Rescan(_)) && self.touch(&actor, &loaded, read, &mut coverage) {
                continue;
            }
            if let Arm::Rescan(reason) = arm {
                coverage.push(Coverage {
                    actor: actor.clone(),
                    reason: reason.to_owned(),
                });
            }
            if matches!(arm, Arm::Hold) {
                continue;
            }
            match streamed {
                None => {}
                Some(Err(reason)) => self.failed(&actor, &loaded, &arm, reason, &mut coverage),
                Some(Ok(streamed)) => {
                    let (mut seat_rows, seat_coverage) = read_buffered(
                        loaded.stream.parser,
                        loaded.source,
                        &streamed,
                        &actor,
                        &loaded.file,
                    );
                    // The window of replies to the human continues from where the
                    // last poll ended it; a first sight or a rescan starts shut.
                    let mut window = false;
                    if streamed.binding.windowed {
                        let held = matches!(arm, Arm::Append)
                            && self.seats.get(&actor).is_some_and(|seat| seat.window);
                        (seat_rows, window) = super::answered(seat_rows, passive.as_deref(), held);
                    }
                    self.steady(
                        &actor,
                        seat_coverage.into_iter().map(|item| item.reason).collect(),
                        &mut coverage,
                    );
                    // The ONE ae-turn filter, after the reader: a hidden turn
                    // counts for this batch and never reaches the rows.
                    let (mut seat_rows, mut seat_hidden): (Vec<super::Row>, Vec<super::Row>) =
                        seat_rows
                            .into_iter()
                            .partition(|row| !super::hidden(row, passive.as_deref()));
                    // A grok `--assistant` stream ending mid-turn: drop the
                    // open run's fragment row and hold the commit point at
                    // its first chunk, so the next poll re-reads and joins
                    // the whole turn. The one-shot prints it as-is.
                    let mut committed = streamed.committed;
                    if let Some(start) = super::hold_at(&streamed, loaded.stream.follow) {
                        seat_rows
                            .retain(|row| !(row.role == Role::Assistant && row.offset == start));
                        committed = start;
                    }
                    hidden.append(&mut seat_hidden);
                    rows.append(&mut seat_rows);
                    let seed = self.seed_for(&actor, streamed.from);
                    self.seats.insert(
                        actor,
                        Seat {
                            identity: loaded.observed.identity,
                            mtime: loaded.observed.mtime,
                            committed,
                            fp: Some(streamed.fp_at(committed, seed)),
                            window,
                        },
                    );
                }
            }
        }
        (rows, hidden, coverage)
    }

    pub(crate) fn step(&mut self, snapshots: Vec<Snapshot>) -> Observation {
        self.step_with(snapshots, |_, _| {})
    }

    /// Only the board driver supplies the journal proof for hidden asks.
    pub(super) fn step_with(
        &mut self,
        snapshots: Vec<Snapshot>,
        restore: impl FnOnce(&mut Vec<super::Row>, &mut Vec<super::Row>),
    ) -> Observation {
        let floor = self.last_day.clone();
        let (mut rows, mut hidden, coverage) = self.read_batch(snapshots);
        restore(&mut rows, &mut hidden);
        let mut rows = super::collect(rows);
        if let Some(since) = self.since {
            rows.retain(|row| row.ts >= since);
            hidden.retain(|row| row.ts >= since);
        }
        if let Some(last) = rows.last() {
            self.last_day = Some(super::clock_text(last.ts).0);
        }
        Observation {
            rows,
            coverage,
            dispatches: super::count_dispatches(&hidden),
            hidden: super::count_hidden(hidden),
            seeds: Vec::new(),
            day_floor: floor,
            retry: Vec::new(),
        }
    }

    /// Emit every steady reason not already printed for this actor, then hold
    /// the new set as printed: a seat that becomes readable prints nothing, one
    /// that becomes unreadable prints its new reason once. Rescan lines never
    /// pass through here — they are loud by ruling.
    /// Every steady reason that stands now, per actor: what a view that
    /// redraws its lane, rather than printing it once, shows on every read.
    pub(crate) fn standing(&self) -> Vec<Coverage> {
        self.printed
            .iter()
            .flat_map(|(actor, reasons)| {
                reasons.iter().map(|reason| Coverage {
                    actor: actor.clone(),
                    reason: reason.clone(),
                })
            })
            .collect()
    }

    /// Drop what stands for a seat that now has nothing to report.
    pub(super) fn quiet(&mut self, actor: &str) {
        self.printed.remove(actor);
    }

    fn steady(&mut self, actor: &str, reasons: Vec<String>, out: &mut Vec<Coverage>) {
        let printed = self.printed.get(actor);
        for reason in &reasons {
            if printed.is_none_or(|printed| !printed.contains(reason)) {
                out.push(Coverage {
                    actor: actor.to_owned(),
                    reason: reason.clone(),
                });
            }
        }
        self.printed.insert(actor.to_owned(), reasons);
    }
}

#[cfg(test)]
mod spec_tests;

#[cfg(test)]
mod tests {
    use super::{Follow, Loaded, Located, Plan, Snapshot};
    use crate::board::{
        Coverage, Hidden, Inputs, Observation, Replies, SeatSeed, Splitter, follow_poll, observe,
        render_batch,
    };
    use crate::tool::ToolKind;
    use std::fmt::Write as _;
    use std::time::{Duration, SystemTime};

    fn human(ts: &str, body: &str) -> String {
        format!(
            r#"{{"type":"user","timestamp":"{ts}","message":{{"role":"user","content":"{body}"}}}}"#
        )
    }

    fn located(identity: u64, len: u64, mtime: u64) -> Located {
        Located {
            identity: (identity, 7),
            len,
            mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(mtime)),
        }
    }

    fn loaded(observed: Located) -> Loaded {
        Loaded {
            file: format!("f#{}:{}", observed.identity.0, observed.identity.1),
            source: ToolKind::Claude,
            stream: crate::board::stream_row(ToolKind::Claude),
            observed,
        }
    }

    /// One poll EXACTLY as the driver drives it: plan, read the file's tail
    /// from the planned offset (the door's own shape), step.
    fn poll(follow: &mut Follow, actor: &str, observed: Located, full: &str) -> Observation {
        let from = match follow.plan(actor, &observed) {
            Plan::Read(from) => from,
            Plan::Hold => panic!("this poll should read"),
        };
        let mut splitter = Splitter::at_seed(from, follow.seed_for(actor, from));
        let at = usize::try_from(from).expect("test offsets fit a usize");
        splitter.feed(&full.as_bytes()[at..]);
        follow.step(vec![Snapshot {
            actor: actor.to_owned(),
            located: Ok(loaded(observed)),
            streamed: Some(Ok(splitter.finish())),
            passive: None,
        }])
    }

    fn hold(follow: &mut Follow, actor: &str, observed: Located) -> Observation {
        assert_eq!(follow.plan(actor, &observed), Plan::Hold);
        follow.step(vec![Snapshot {
            actor: actor.to_owned(),
            located: Ok(loaded(observed)),
            streamed: None,
            passive: None,
        }])
    }

    fn failing(actor: &str, observed: Located, reason: &'static str) -> Snapshot {
        Snapshot {
            actor: actor.to_owned(),
            located: Ok(loaded(observed)),
            streamed: Some(Err(reason)),
            passive: None,
        }
    }

    /// One synthetic grok line: a text chunk, or a content-free record.
    fn grok_line(kind: &str, text: Option<&str>) -> String {
        let content = text.map_or(String::new(), |text| {
            format!(r#","content":{{"type":"text","text":"{text}"}}"#)
        });
        format!(
            r#"{{"timestamp":1789549200,"method":"session/update","params":{{"sessionId":"s","update":{{"sessionUpdate":"{kind}"{content}}}}}}}"#
        )
    }

    /// One grok poll exactly as the driver drives it, through the flag.
    fn poll_grok(
        follow: &mut Follow,
        actor: &str,
        observed: Located,
        full: &str,
        assistant: bool,
    ) -> Observation {
        let from = match follow.plan(actor, &observed) {
            Plan::Read(from) => from,
            Plan::Hold => panic!("this poll should read"),
        };
        let mut splitter = Splitter::at_seed(from, follow.seed_for(actor, from));
        let at = usize::try_from(from).expect("test offsets fit a usize");
        splitter.feed(&full.as_bytes()[at..]);
        follow.step(vec![Snapshot {
            actor: actor.to_owned(),
            located: Ok(Loaded {
                source: ToolKind::Grok,
                stream: crate::board::stream_row(ToolKind::Grok),
                ..loaded(observed)
            }),
            streamed: Some(Ok(splitter.finish().with_assistant(assistant))),
            passive: None,
        }])
    }

    #[test]
    fn an_append_streams_from_the_commit_point_with_absolute_offsets() {
        let mut follow = Follow::seeded(&[], &[], None);
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, first.len() as u64, 1),
            &first,
        );
        assert_eq!(batch.rows.len(), 1);
        assert_eq!(batch.rows[0].offset, 0);
        assert!(batch.coverage.is_empty(), "a first sight is not a rescan");
        let full = format!("{first}{}\n", human("2026-09-16T09:01:00Z", "two"));
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, full.len() as u64, 2),
            &full,
        );
        assert_eq!(batch.rows.len(), 1, "only the new record prints");
        assert_eq!(batch.rows[0].body, "two");
        assert_eq!(batch.rows[0].offset, first.len() as u64, "absolute offset");
    }

    #[test]
    fn seeded_offsets_continue_the_first_pass_and_an_unchanged_file_holds() {
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        let mut follow = Follow::seeded(
            &[SeatSeed {
                actor: "s:lead".to_owned(),
                identity: (1, 7),
                mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                committed: first.len() as u64,
                fp: crate::board::fnv_fold(crate::board::FNV_BASIS, first.as_bytes()),
                last_row_ts: None,
                window: false,
            }],
            &[],
            None,
        );
        let full = format!("{first}{}\n", human("2026-09-16T09:01:00Z", "two"));
        let observed = located(1, full.len() as u64, 2);
        let batch = poll(&mut follow, "s:lead", observed, &full);
        assert_eq!(batch.rows.len(), 1);
        assert_eq!(batch.rows[0].offset, first.len() as u64, "the seed binds");
        let batch = hold(&mut follow, "s:lead", observed);
        assert!(batch.rows.is_empty());
        assert!(batch.coverage.is_empty());
    }

    #[test]
    fn identity_change_same_size_rewrite_and_shrink_each_rescan_loudly() {
        let mut follow = Follow::seeded(&[], &[], None);
        let full = format!("{}\n", human("2026-09-16T09:00:00Z", "words"));
        let len = full.len() as u64;
        poll(&mut follow, "s:lead", located(1, len, 1), &full);

        let batch = poll(&mut follow, "s:lead", located(2, len, 2), &full);
        assert_eq!(batch.coverage[0].reason, "transcript replaced — rescanned");
        assert_eq!(batch.rows.len(), 1, "every row prints again");
        assert_eq!(batch.rows[0].offset, 0);

        let rewritten = full.replace("words", "other");
        assert_eq!(rewritten.len() as u64, len, "same-length different bytes");
        let batch = poll(&mut follow, "s:lead", located(2, len, 3), &rewritten);
        assert_eq!(batch.coverage[0].reason, "transcript rewritten — rescanned");
        assert_eq!(batch.rows.len(), 1);

        let small = &full[..(len / 2) as usize];
        let batch = poll(&mut follow, "s:lead", located(2, len / 2, 4), small);
        assert_eq!(batch.coverage[0].reason, "transcript replaced — rescanned");
    }

    #[test]
    fn a_failed_rescan_names_the_generation_once_and_retries_from_zero() {
        let mut follow = Follow::seeded(&[], &[], None);
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        poll(
            &mut follow,
            "s:lead",
            located(1, first.len() as u64, 1),
            &first,
        );
        let replaced = format!("{}\n", human("2026-09-16T09:01:00Z", "two"));
        let observed = located(2, replaced.len() as u64, 2);
        let batch = follow.step(vec![Snapshot {
            actor: "s:lead".to_owned(),
            located: Ok(loaded(observed)),
            streamed: Some(Err("transcript unreadable")),
            passive: None,
        }]);
        assert_eq!(batch.coverage[0].reason, "transcript replaced — rescanned");
        let batch = poll(&mut follow, "s:lead", observed, &replaced);
        assert_eq!(batch.rows.len(), 1, "the new generation reads from zero");
        assert_eq!(batch.rows[0].offset, 0);
        assert!(
            batch.coverage.is_empty(),
            "the generation change is named once, not every poll"
        );
    }

    #[test]
    fn a_torn_tail_holds_the_commit_point_and_the_retry_completes_it() {
        let mut follow = Follow::seeded(&[], &[], None);
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        let commit = first.len() as u64;
        poll(&mut follow, "s:lead", located(1, commit, 1), &first);

        let record = human("2026-09-16T09:01:00Z", "torn then whole");
        let torn = format!("{first}{}", &record[..record.len() / 2]);
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, torn.len() as u64, 2),
            &torn,
        );
        assert!(batch.rows.is_empty(), "a torn tail is never trusted");
        assert_eq!(batch.coverage[0].reason, "torn last record");

        let whole = format!("{first}{record}\n");
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, whole.len() as u64, 3),
            &whole,
        );
        assert_eq!(batch.rows.len(), 1, "the retry completes the record");
        assert_eq!(batch.rows[0].offset, commit, "the commit point held");
        assert_eq!(batch.rows[0].body, "torn then whole");
    }

    #[test]
    fn coverage_prints_when_it_changes_never_every_poll() {
        let mut follow = Follow::seeded(&[], &[], None);
        let full = format!("{}\n", human("2026-09-16T09:00:00Z", "words"));
        let observed = located(1, full.len() as u64, 1);
        let batch = follow.step(vec![failing("s:lead", observed, "transcript unreadable")]);
        assert_eq!(batch.coverage.len(), 1, "the new reason prints once");
        let batch = follow.step(vec![failing("s:lead", observed, "transcript unreadable")]);
        assert!(batch.coverage.is_empty(), "the same reason does not repeat");
        let batch = poll(&mut follow, "s:lead", observed, &full);
        assert!(
            batch.coverage.is_empty(),
            "becoming readable prints nothing"
        );
        assert_eq!(batch.rows.len(), 1);
        let later = located(1, full.len() as u64 + 1, 2);
        let batch = follow.step(vec![failing("s:lead", later, "transcript unreadable")]);
        assert_eq!(batch.coverage.len(), 1, "a fresh failure prints again");
    }

    #[test]
    fn a_reason_the_first_pass_printed_does_not_repeat() {
        let printed = Coverage {
            actor: "s:lead".to_owned(),
            reason: "transcript unreadable".to_owned(),
        };
        let mut follow = Follow::seeded(&[], std::slice::from_ref(&printed), None);
        let batch = follow.step(vec![failing(
            "s:lead",
            located(1, 10, 1),
            "transcript unreadable",
        )]);
        assert!(batch.coverage.is_empty(), "the first pass already said it");
    }

    #[test]
    fn two_seats_on_one_identity_each_hold_their_own_commit_point() {
        // ONE file per home carries several seats (agy's history): offsets are
        // per (seat, file), so an append prints once per seat and one seat's
        // read never advances another's commit point.
        let mut follow = Follow::seeded(&[], &[], None);
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        let observed = located(1, first.len() as u64, 1);
        for actor in ["s:a", "s:b"] {
            let batch = poll(&mut follow, actor, observed, &first);
            assert_eq!(batch.rows.len(), 1, "{actor} reads the first sight once");
        }
        let full = format!("{first}{}\n", human("2026-09-16T09:01:00Z", "two"));
        let observed = located(1, full.len() as u64, 2);
        for actor in ["s:a", "s:b"] {
            let batch = poll(&mut follow, actor, observed, &full);
            assert_eq!(batch.rows.len(), 1, "{actor} sees the append once");
            assert_eq!(batch.rows[0].body, "two");
            assert_eq!(batch.rows[0].offset, first.len() as u64, "absolute");
        }
        let batch = hold(&mut follow, "s:a", observed);
        assert!(batch.rows.is_empty(), "the other seat kept reading");
    }

    #[test]
    fn an_open_grok_run_holds_and_completes_next_poll() {
        let human = grok_line("user_message_chunk", Some("human words"));
        let first = grok_line("agent_message_chunk", Some("syn"));
        let second = grok_line("agent_message_chunk", Some("thetic"));
        let open = format!("{human}\n{first}\n{second}\n");
        let at = (human.len() + 1) as u64;
        let mut follow = Follow::seeded(&[], &[], None);
        let seen = located(1, open.len() as u64, 1);
        let batch = poll_grok(&mut follow, "s:lead", seen, &open, true);
        assert_eq!(batch.rows.len(), 1, "the fragment row drops");
        assert_eq!(batch.rows[0].body, "human words");
        assert_eq!(follow.plan("s:lead", &seen), Plan::Read(at), "holds");
        let whole = format!("{open}{}\n", grok_line("turn_completed", None));
        let batch = poll_grok(
            &mut follow,
            "s:lead",
            located(1, whole.len() as u64, 2),
            &whole,
            true,
        );
        assert_eq!(batch.rows.len(), 1);
        assert_eq!(batch.rows[0].body, "synthetic");
        assert_eq!(batch.rows[0].offset, at);
        // Flag off: no hold, the agent chunks stay silent, the poll commits.
        let mut follow = Follow::seeded(&[], &[], None);
        let batch = poll_grok(&mut follow, "s:lead", seen, &open, false);
        assert_eq!(batch.rows.len(), 1);
        assert_eq!(follow.plan("s:lead", &seen), Plan::Hold);
    }

    #[test]
    fn the_floor_is_the_first_pass_day_until_a_row_moves_it() {
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        let mut follow = Follow::seeded(
            &[SeatSeed {
                actor: "s:lead".to_owned(),
                identity: (1, 7),
                mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                committed: first.len() as u64,
                fp: crate::board::fnv_fold(crate::board::FNV_BASIS, first.as_bytes()),
                last_row_ts: Some(1_789_549_200_000_000),
                window: false,
            }],
            &[],
            None,
        );
        let full = format!("{first}{}\n", human("2026-09-16T10:00:00Z", "two"));
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, full.len() as u64, 2),
            &full,
        );
        assert_eq!(batch.rows.len(), 1);
        let text = render_batch(&batch, false, None);
        assert!(!text.contains("# 2026-09-16"), "{text}");
        let next = format!("{full}{}\n", human("2026-09-17T09:00:00Z", "new day"));
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, next.len() as u64, 3),
            &next,
        );
        let text = render_batch(&batch, false, None);
        assert!(
            text.contains("# 2026-09-17 UTC\n## 09:00:00 s:lead"),
            "{text}"
        );
    }

    #[test]
    fn a_since_filtered_first_pass_leaves_no_floor_behind() {
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "one"));
        let mut follow = Follow::seeded(
            &[SeatSeed {
                actor: "s:lead".to_owned(),
                identity: (1, 7),
                mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                committed: first.len() as u64,
                fp: crate::board::fnv_fold(crate::board::FNV_BASIS, first.as_bytes()),
                last_row_ts: Some(1_789_549_200_000_000),
                window: false,
            }],
            &[],
            Some(1_789_549_200_000_001),
        );
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, first.len() as u64, 2),
            &first,
        );
        assert!(batch.rows.is_empty(), "the seed row is older than since");
        assert_eq!(batch.day_floor, None, "nothing printed, no floor");
    }

    const PRIOR_CURRENT: &str = "0199c0de-4444-4890-abcd-ef0123456789";
    const PRIOR_PRIOR: &str = "0199c0de-5555-4890-abcd-ef0123456789";

    /// A session dir whose meta carries a current id plus one recorded prior,
    /// with a readable transcript for each. Returns the root and the current
    /// transcript's path.
    #[allow(
        clippy::disallowed_methods,
        reason = "a test: plants its own scratch session to drive the follow"
    )]
    fn prior_session(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "ae-board-follow-prior-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("claude");
        let dir = store.join("projects").join("work");
        std::fs::create_dir_all(&dir).expect("project dir");
        for (id, body) in [(PRIOR_CURRENT, "current"), (PRIOR_PRIOR, "prior")] {
            std::fs::write(
                dir.join(format!("{id}.jsonl")),
                format!(
                    "{{\"type\":\"user\",\"timestamp\":\"2026-09-16T09:00:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"{body} words\"}}}}\n"
                ),
            )
            .expect("transcript");
        }
        let session = root.join("sessions").join("one");
        std::fs::create_dir_all(&session).expect("session dir");
        std::fs::write(
            session.join("meta"),
            format!(
                "schema=2\nseat.main=lead\nharness_session.main={PRIOR_CURRENT}\nharness_session_prior.main={PRIOR_PRIOR}\nagent_bin.main=claude\nconfig_home.main={}\n",
                store.display()
            ),
        )
        .expect("meta");
        (root, dir.join(format!("{PRIOR_CURRENT}.jsonl")))
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test: drives its own scratch session and removes it"
    )]
    fn predecessors_print_on_the_first_pass_and_no_poll_revisits_them() {
        let (root, current) = prior_session("once");
        let sessions = vec![crate::usage::SessionInput {
            name: "one".to_owned(),
            path: root.join("sessions").join("one"),
        }];
        let inputs = Inputs {
            home: Some(root.as_path()),
            sessions: &sessions,
            replies: crate::board::Replies::Off,
        };
        let first = observe(&inputs, None);
        assert_eq!(first.rows.len(), 2, "current plus its predecessor");
        assert!(first.coverage.is_empty());
        let text = render_batch(&first, false, None);
        assert!(text.contains("· prior 1"), "{text}");
        let mut follow = Follow::seeded(&first.seeds, &first.coverage, None);
        let mut body = std::fs::read_to_string(&current).expect("transcript");
        let _ = writeln!(
            body,
            "{}",
            human("2026-09-16T10:00:00Z", "new current words")
        );
        std::fs::write(&current, &body).expect("append");
        let batch = follow_poll(&inputs, &mut follow);
        assert_eq!(batch.rows.len(), 1, "only the new current row prints");
        assert_eq!(batch.rows[0].generation, 0);
        assert_eq!(batch.rows[0].body, "new current words");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn since_applies_to_every_batch() {
        let mut follow = Follow::seeded(&[], &[], Some(1_789_549_200_000_000));
        let full = format!(
            "{}\n{}\n",
            human("2026-09-16T08:59:59Z", "too early"),
            human("2026-09-16T09:00:00Z", "exactly since")
        );
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, full.len() as u64, 1),
            &full,
        );
        let bodies: Vec<&str> = batch.rows.iter().map(|row| row.body.as_str()).collect();
        assert_eq!(bodies, ["exactly since"]);
    }

    #[test]
    fn a_batch_counts_only_the_turns_it_hid() {
        let mut follow = Follow::seeded(&[], &[], None);
        // The live store writes a leading space before the marker, which is
        // exactly what the reader passes through and this filter must catch.
        let marker = format!(" {}", crate::provenance::peer("x"));
        let full = format!(
            "{}\n{}\n{}\n",
            human("2026-09-16T09:00:00Z", "human words"),
            human("2026-09-16T09:00:01Z", &marker),
            human("2026-09-16T09:00:02Z", "later words")
        );
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, full.len() as u64, 1),
            &full,
        );
        assert_eq!(batch.rows.len(), 2, "the ae turn never reaches the rows");
        assert_eq!(
            batch.hidden,
            [Hidden {
                actor: "s:lead".to_owned(),
                count: 1,
            }]
        );
        // A poll that hid nothing prints no line.
        let more = format!("{full}{}\n", human("2026-09-16T09:00:03Z", "new words"));
        let batch = poll(
            &mut follow,
            "s:lead",
            located(1, more.len() as u64, 2),
            &more,
        );
        assert!(batch.hidden.is_empty(), "nothing hidden this batch");
    }

    fn said(ts: &str, body: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","message":{{"role":"assistant","content":[{{"type":"text","text":"{body}"}}]}}}}"#
        )
    }

    /// One poll of a seat read for `replies`, exactly as the driver drives it.
    fn poll_for(
        follow: &mut Follow,
        source: ToolKind,
        observed: Located,
        full: &str,
        replies: Replies,
    ) -> Observation {
        let from = match follow.plan("s:lead", &observed) {
            Plan::Read(from) => from,
            Plan::Hold => panic!("this poll should read"),
        };
        let mut splitter = Splitter::at_seed(from, follow.seed_for("s:lead", from));
        let at = usize::try_from(from).expect("test offsets fit a usize");
        splitter.feed(&full.as_bytes()[at..]);
        follow.step(vec![Snapshot {
            actor: "s:lead".to_owned(),
            located: Ok(Loaded {
                source,
                stream: crate::board::stream_row(source),
                ..loaded(observed)
            }),
            streamed: Some(Ok(splitter.finish().with_replies(replies))),
            passive: None,
        }])
    }

    /// Append one record to the growing claude transcript and poll for the
    /// bodies it prints.
    fn grow(follow: &mut Follow, full: &mut String, line: &str) -> Vec<String> {
        full.push_str(line);
        full.push('\n');
        let seen = located(1, full.len() as u64, full.len() as u64);
        let batch = poll_for(follow, ToolKind::Claude, seen, full, Replies::ToHuman);
        batch.rows.into_iter().map(|row| row.body).collect()
    }

    #[test]
    fn the_window_of_replies_to_the_human_carries_across_polls() {
        let mut follow = Follow::seeded(&[], &[], None);
        let mut full = String::new();
        let marked = human("2026-09-16T09:00:03Z", &crate::provenance::peer("worker"));
        let steps = [
            (human("2026-09-16T09:00:00Z", "typed"), vec!["typed"]),
            (said("2026-09-16T09:00:01Z", "answer"), vec!["answer"]),
            (said("2026-09-16T09:00:02Z", "more"), vec!["more"]),
            (marked, vec![]),
            (said("2026-09-16T09:00:04Z", "to the worker"), vec![]),
            (said("2026-09-16T09:00:05Z", "still not yours"), vec![]),
            (
                human("2026-09-16T09:00:06Z", "typed again"),
                vec!["typed again"],
            ),
            (
                said("2026-09-16T09:00:07Z", "answer again"),
                vec!["answer again"],
            ),
        ];
        for (line, shown) in steps {
            assert_eq!(grow(&mut follow, &mut full, &line), shown, "{line}");
        }
    }

    #[test]
    fn a_seed_hands_its_window_to_the_first_poll_and_a_rescan_starts_shut() {
        let first = format!("{}\n", human("2026-09-16T09:00:00Z", "typed"));
        let full = format!("{first}{}\n", said("2026-09-16T09:00:01Z", "answer"));
        for (window, shown) in [(true, vec!["answer"]), (false, vec![])] {
            let mut follow = Follow::seeded(
                &[SeatSeed {
                    actor: "s:lead".to_owned(),
                    identity: (1, 7),
                    mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                    committed: first.len() as u64,
                    fp: crate::board::fnv_fold(crate::board::FNV_BASIS, first.as_bytes()),
                    last_row_ts: None,
                    window,
                }],
                &[],
                None,
            );
            let seen = located(1, full.len() as u64, 2);
            let batch = poll_for(&mut follow, ToolKind::Claude, seen, &full, Replies::ToHuman);
            let bodies: Vec<&str> = batch.rows.iter().map(|row| row.body.as_str()).collect();
            assert_eq!(bodies, shown, "the seed window {window}");
        }
        // The held window is open here, yet a rescan reads from zero and shut.
        let mut follow = Follow::seeded(
            &[SeatSeed {
                actor: "s:lead".to_owned(),
                identity: (1, 7),
                mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                committed: 10,
                fp: 0,
                last_row_ts: None,
                window: true,
            }],
            &[],
            None,
        );
        let replaced = format!("{}\n", said("2026-09-16T09:00:02Z", "orphan"));
        let seen = located(2, replaced.len() as u64 + 10, 3);
        let batch = poll_for(
            &mut follow,
            ToolKind::Claude,
            seen,
            &replaced,
            Replies::ToHuman,
        );
        assert_eq!(batch.coverage[0].reason, "transcript replaced — rescanned");
        assert!(batch.rows.is_empty(), "a rescan opens no window by itself");
    }

    #[test]
    fn a_grok_reply_held_open_keeps_its_window_until_the_run_completes() {
        let typed = grok_line("user_message_chunk", Some("human words"));
        let marked = grok_line("user_message_chunk", Some(&crate::provenance::peer("x")));
        let mut follow = Follow::seeded(&[], &[], None);
        let mut full = format!(
            "{typed}\n{}\n",
            grok_line("agent_message_chunk", Some("syn"))
        );
        let seen = located(1, full.len() as u64, 1);
        let batch = poll_for(&mut follow, ToolKind::Grok, seen, &full, Replies::ToHuman);
        let bodies: Vec<&str> = batch.rows.iter().map(|row| row.body.as_str()).collect();
        assert_eq!(bodies, ["human words"], "the open run is held back");
        let at = (typed.len() + 1) as u64;
        assert_eq!(
            follow.plan("s:lead", &seen),
            Plan::Read(at),
            "held at the run"
        );
        let _ = write!(
            full,
            "{}\n{}\n{marked}\n{}\n{}\n",
            grok_line("agent_message_chunk", Some("thetic")),
            grok_line("turn_completed", None),
            grok_line("agent_message_chunk", Some("for the worker")),
            grok_line("turn_completed", None),
        );
        let seen = located(1, full.len() as u64, 2);
        let batch = poll_for(&mut follow, ToolKind::Grok, seen, &full, Replies::ToHuman);
        let bodies: Vec<&str> = batch.rows.iter().map(|row| row.body.as_str()).collect();
        assert_eq!(
            bodies,
            ["synthetic"],
            "joined once, the marked turn's run hidden"
        );
    }

    #[test]
    fn a_damaged_line_inside_a_held_grok_run_hides_the_whole_joined_run() {
        let typed = grok_line("user_message_chunk", Some("human words"));
        let mut follow = Follow::seeded(&[], &[], None);
        let mut full = format!(
            "{typed}\n{}\n",
            grok_line("agent_message_chunk", Some("syn"))
        );
        let seen = located(1, full.len() as u64, 1);
        let batch = poll_for(&mut follow, ToolKind::Grok, seen, &full, Replies::ToHuman);
        assert_eq!(batch.rows.len(), 1, "only the human line: the run is held");
        let _ = write!(
            full,
            "not json\n{}\n{}\n",
            grok_line("agent_message_chunk", Some("thetic")),
            grok_line("turn_completed", None),
        );
        let seen = located(1, full.len() as u64, 2);
        let batch = poll_for(&mut follow, ToolKind::Grok, seen, &full, Replies::ToHuman);
        assert!(batch.rows.is_empty(), "the damaged run shows in no part");
        let _ = writeln!(full, "{}", grok_line("agent_message_chunk", Some("later")));
        let seen = located(1, full.len() as u64, 3);
        let batch = poll_for(&mut follow, ToolKind::Grok, seen, &full, Replies::ToHuman);
        assert!(batch.rows.is_empty(), "and the window stays shut after it");
    }
}
