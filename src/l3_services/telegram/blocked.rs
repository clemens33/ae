//! Blocked episodes: a target that refused a phone message, since when, why,
//! and whether the owner was told. One JSON array in the bridge's state
//! directory, so an episode outlives a give-up and a bridge restart.

use std::io;
use std::path::Path;

use super::{durable_write, read_regular_file};
use crate::json::Value;

/// The file the episodes live in, inside the telegram state directory.
pub(super) const FILE: &str = "blocked.json";

/// How long a target refuses before the owner is told.
const ALARM_AFTER_SECS: i64 = 180;

/// An episode ends when its target takes an ask or is restarted. ae sees no
/// other recovery, such as a draft cleared at the keyboard, so an episode also
/// ends this long after its last refusal: otherwise the next block of that
/// target would never be told.
const QUIET_SECS: i64 = 12 * 60 * 60;

/// One blocked target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Episode {
    /// The session asked.
    pub session: String,
    /// Its session id.
    pub session_id: String,
    /// The seat named, or empty for the chat's own router.
    pub seat: String,
    /// The first refusal, epoch seconds.
    pub since: i64,
    /// The latest refusal, epoch seconds.
    pub last: i64,
    /// The latest refusal's reason.
    pub reason: String,
    /// Whether the chat accepted the alarm.
    pub told: bool,
}

impl Episode {
    /// Whether `other` blocks the same target.
    fn same_target(&self, other: &Self) -> bool {
        self.session_id == other.session_id && self.seat == other.seat
    }

    /// Whether the owner is owed this episode's alarm at `now`.
    fn due(&self, now: i64) -> bool {
        !self.told && now.saturating_sub(self.since) >= ALARM_AFTER_SECS
    }

    fn quiet(&self, now: i64) -> bool {
        now.saturating_sub(self.last) > QUIET_SECS
    }
}

/// Read the episodes of one file: an entry without a session id or an onset is
/// dropped, and a file that is not one JSON array holds none.
#[must_use]
pub fn parse_blocked(text: &str) -> Vec<Episode> {
    let Ok(Value::Arr(entries)) = crate::json::parse(text.trim_end()) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let word = |key| entry.get_str(key).unwrap_or_default().to_owned();
            let number = |key| match entry.get(key) {
                Some(Value::Num(number)) => Some(*number),
                _ => None,
            };
            let episode = Episode {
                session: word("session"),
                session_id: word("session_id"),
                seat: word("seat"),
                since: number("since")?,
                last: number("last")?,
                reason: word("reason"),
                told: number("told") == Some(1),
            };
            (!episode.session_id.is_empty()).then_some(episode)
        })
        .collect()
}

/// The one JSON array that records `episodes`.
#[must_use]
pub fn render_blocked(episodes: &[Episode]) -> String {
    let entries = episodes.iter().map(|episode| {
        Value::obj([
            ("session", Value::str(episode.session.clone())),
            ("session_id", Value::str(episode.session_id.clone())),
            ("seat", Value::str(episode.seat.clone())),
            ("since", Value::Num(episode.since)),
            ("last", Value::Num(episode.last)),
            ("reason", Value::str(episode.reason.clone())),
            ("told", Value::Num(i64::from(episode.told))),
        ])
    });
    format!("{}\n", Value::Arr(entries.collect()).render())
}

fn load(state: &Path) -> Vec<Episode> {
    read_regular_file(&state.join(FILE))
        .map_or_else(|_| Vec::new(), |(text, _)| parse_blocked(&text))
}

/// Rewrite the episodes `edit` changes; an unchanged list writes nothing.
fn edit(state: &Path, edit: impl FnOnce(&mut Vec<Episode>)) -> io::Result<()> {
    let before = load(state);
    let mut after = before.clone();
    edit(&mut after);
    if after == before {
        return Ok(());
    }
    durable_write(&state.join(FILE), &render_blocked(&after))
}

/// Record the refusal `seen` (its `since` and `last` are this refusal's time):
/// it joins the target's running episode, else it opens one.
pub(super) fn refused(state: &Path, seen: Episode) -> io::Result<()> {
    edit(state, |episodes| {
        episodes.retain(|episode| !episode.quiet(seen.last));
        match episodes
            .iter_mut()
            .find(|episode| episode.same_target(&seen))
        {
            Some(running) => {
                running.last = seen.last;
                running.reason = seen.reason;
                running.session = seen.session;
            }
            None => episodes.push(seen),
        }
    })
}

/// A target that took an ask is not blocked.
pub(super) fn took(state: &Path, session_id: &str, seat: &str) -> io::Result<()> {
    edit(state, |episodes| {
        episodes.retain(|episode| episode.session_id != session_id || episode.seat != seat);
    })
}

/// Every episode of session `session_id` ends: its seats were restarted.
pub(super) fn restarted(state: &Path, session_id: &str) -> io::Result<()> {
    edit(state, |episodes| {
        episodes.retain(|episode| episode.session_id != session_id);
    })
}

/// The episodes whose alarm is owed at `now`; quiet ones end here.
pub(super) fn due(state: &Path, now: i64) -> Vec<Episode> {
    let mut owed = Vec::new();
    // A list that cannot be rewritten still names what is owed.
    let _ = edit(state, |episodes| {
        episodes.retain(|episode| !episode.quiet(now));
        owed.extend(episodes.iter().filter(|episode| episode.due(now)).cloned());
    });
    owed
}

/// The chat accepted `alarmed`'s alarm.
pub(super) fn told(state: &Path, alarmed: &Episode) -> io::Result<()> {
    edit(state, |episodes| {
        for episode in episodes.iter_mut() {
            if episode.same_target(alarmed) && episode.since == alarmed.since {
                episode.told = true;
            }
        }
    })
}

/// The one alarm of `episode` as the chat is told at `now`.
pub(super) fn alarm(episode: &Episode, now: i64) -> String {
    let of_day = episode.since.rem_euclid(86_400);
    let seat = match episode.seat.as_str() {
        "" => "the lead pair",
        seat => seat,
    };
    let reason = match episode.reason.as_str() {
        "" => "no reason was given",
        reason => reason,
    };
    format!(
        "ae cannot deliver your message to {seat} in {} since {:02}:{:02} UTC ({} min): {reason}\n\
         {}",
        episode.session,
        of_day / 3600,
        of_day % 3600 / 60,
        now.saturating_sub(episode.since) / 60,
        super::routing::RECOVERY_HINT,
    )
}

#[cfg(test)]
mod tests {
    use super::{Episode, parse_blocked, render_blocked};

    #[test]
    fn episodes_read_back_as_written_and_damage_reads_as_none() {
        let episode = Episode {
            session: "work".to_owned(),
            session_id: "id".to_owned(),
            seat: String::new(),
            since: 1,
            last: 2,
            reason: "composer \"occupied\"\n".to_owned(),
            told: true,
        };
        assert_eq!(
            parse_blocked(&render_blocked(std::slice::from_ref(&episode))),
            [episode]
        );
        for damaged in [
            "",
            "{",
            "{}",
            "[1,null,\"x\"]",
            r#"[{"session_id":"id","since":"1","last":2}]"#,
            r#"[{"since":1,"last":2}]"#,
        ] {
            assert_eq!(parse_blocked(damaged), [], "{damaged:?}");
        }
    }
}
