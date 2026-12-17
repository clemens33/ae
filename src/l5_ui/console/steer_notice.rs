//! The one line that says a busy steer of the orchestrator's main seat is off,
//! and why ([`crate::run::steer::off`]): the reason, the settle rule and the
//! wording live here alone. The chat prints each new line once, `ae app` and
//! `ae web` show the line that stands. Nothing stands while the steer is on.

use std::time::{Duration, Instant};

use crate::run::steer::Off;

/// How long a start without a proved record stands before the line says so: a
/// launch names its process before it has asked the version, which ends after
/// three seconds at most.
const SETTLE: Duration = Duration::from_secs(10);

/// What the chat has said of the steer, and which start has had no proved record
/// since when.
#[derive(Debug, Default)]
pub(super) struct Notice {
    missing: Option<(String, Instant)>,
    shown: Option<String>,
}

impl Notice {
    /// A pass that could not read the seat's record: a missing one must stand
    /// unbroken, so its time starts again. What was said stays said.
    pub(super) fn unread(&mut self) {
        self.missing = None;
    }

    /// `line` for the chat to print: once, until another line or none stands.
    pub(super) fn unsaid(&mut self, line: String) -> Option<String> {
        (self.shown.as_ref() != Some(&line)).then(|| {
            self.shown = Some(line.clone());
            line
        })
    }

    /// The chat's line at `now`: [`Notice::standing`], then [`Notice::unsaid`].
    #[cfg(test)]
    fn next(&mut self, off: Option<Off>, now: Instant) -> Option<String> {
        let line = self.standing(off, now)?;
        self.unsaid(line)
    }

    /// The line that stands at `now`; `None` while the steer is on, and while a
    /// start without a proved record is still inside its time to record itself.
    pub(super) fn standing(&mut self, off: Option<Off>, now: Instant) -> Option<String> {
        let reason = match off {
            None => {
                *self = Self::default();
                return None;
            }
            Some(Off::Reason(reason)) => {
                self.missing = None;
                reason
            }
            Some(Off::Unrecorded(start)) => {
                let since = match &self.missing {
                    Some((known, since)) if *known == start => *since,
                    // Another start has its own time to record itself.
                    _ => {
                        self.missing = Some((start, now));
                        now
                    }
                };
                if now.saturating_duration_since(since) < SETTLE {
                    return None;
                }
                "ae has no valid record of this start".to_owned()
            }
        };
        Some(format!(
            "codex busy steer is off: {reason}; messages wait until the turn ends"
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Notice, Off, SETTLE};

    #[test]
    fn a_reason_is_said_once_and_again_only_when_it_changes() {
        let (mut notice, now) = (Notice::default(), Instant::now());
        let keymap = || {
            Some(Off::Reason(
                "the codex config binds Enter, submit or queue".to_owned(),
            ))
        };
        assert_eq!(
            notice.next(keymap(), now).as_deref(),
            Some(
                "codex busy steer is off: the codex config binds Enter, submit or queue; messages wait until the turn ends"
            )
        );
        assert_eq!(notice.next(keymap(), now), None, "said already");
        let other = Some(Off::Reason("codex 0.179.0 is not measured".to_owned()));
        assert!(notice.next(other, now).is_some(), "another reason");
        assert!(notice.next(keymap(), now).is_some(), "the first one again");
        assert_eq!(notice.next(None, now), None, "the steer is on");
        assert!(notice.next(keymap(), now).is_some(), "off once more");
    }

    #[test]
    fn a_line_stands_on_every_read_whatever_the_chat_has_said() {
        let (mut notice, now) = (Notice::default(), Instant::now());
        let off = || Some(Off::Reason("codex 0.179.0 is not measured".to_owned()));
        let line = "codex busy steer is off: codex 0.179.0 is not measured; messages wait until the turn ends";
        assert_eq!(notice.standing(off(), now).as_deref(), Some(line));
        assert_eq!(
            notice.standing(off(), now).as_deref(),
            Some(line),
            "it stands"
        );
        assert_eq!(notice.unsaid(line.to_owned()).as_deref(), Some(line));
        assert_eq!(
            notice.standing(off(), now).as_deref(),
            Some(line),
            "said or not"
        );
        assert_eq!(notice.unsaid(line.to_owned()), None, "said already");
        assert_eq!(notice.standing(None, now), None, "the steer is on");
        assert!(notice.unsaid(line.to_owned()).is_some(), "off once more");
    }

    #[test]
    fn a_missing_record_is_said_only_after_it_stood_unbroken() {
        let (mut notice, start) = (Notice::default(), Instant::now());
        let missing = || Some(Off::Unrecorded("L main:L:7".to_owned()));
        let just_before = start + SETTLE.saturating_sub(Duration::from_millis(1));
        assert_eq!(notice.next(missing(), start), None);
        assert_eq!(notice.next(missing(), just_before), None);
        assert_eq!(notice.next(None, just_before), None, "the record came");
        assert_eq!(notice.next(missing(), start + SETTLE), None);
        notice.unread();
        let late = start + SETTLE + SETTLE;
        assert_eq!(notice.next(missing(), late), None, "a pass read nothing");
        let said = notice.next(missing(), late + SETTLE);
        assert!(said.is_some_and(|line| line.contains("no valid record")));
        notice.unread();
        let again = late + SETTLE + SETTLE;
        assert_eq!(notice.next(missing(), again), None);
        assert_eq!(notice.next(missing(), again + SETTLE), None, "said already");
    }

    #[test]
    fn another_start_gets_its_own_time_to_record_itself() {
        let (mut notice, start) = (Notice::default(), Instant::now());
        let missing = |pid: u32| Some(Off::Unrecorded(format!("L main:L:{pid}")));
        let half = SETTLE / 2;
        assert_eq!(notice.next(missing(7), start), None);
        assert_eq!(notice.next(missing(7), start + half), None);
        let began = start + SETTLE;
        assert_eq!(notice.next(missing(8), began), None, "a start just begun");
        assert_eq!(notice.next(missing(8), began + half), None);
        assert!(notice.next(missing(8), began + SETTLE).is_some());
    }
}
