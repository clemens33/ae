//! Route a targetless owner line once. Only an ordinary session can write
//! across sessions, and only to the orchestrator. That is also the lock order.
//! The source holds its decision through delivery. The destination checks
//! the source's episode key too, to repair a lost receipt after a restart.

use super::{ACTOR, Event, Journal, Timestamp, Write, store, told_of, tracked};
use crate::inventory::Roots;
use crate::watchdog::login;
use std::path::{Path, PathBuf};

/// A helper can finish a move after the cycle that started it has ended.
pub(crate) fn tell_outcome(dir: &Path, session: &str, reference: &str, message: &str) {
    let journal = Journal {
        meta_dir: dir,
        session,
    };
    // The leg ends here. A failed remote append still gets a local chat.
    let _ = journal.route(reference, message, &mut std::io::sink(), true, |events| {
        !events.iter().any(|row| told_of(row) == Some(reference))
    });
}

/// The destination journal itself remembers a delivery even when the
/// watchdog stopped before its source could append the receipt.
fn new_chat(events: &[Event], key: &str, text: &str, now: Timestamp) -> Option<String> {
    (!events.iter().any(|row| told_of(row) == Some(key)))
        .then(|| tracked::chat_line_for(now, ACTOR, "", key, text))
}

/// A move leg resolves its session directory. The seat can still record
/// the linked spelling of that home. Compare directories, never overlays:
/// two different homes can share a config file.
pub(super) fn owner_seat(bytes: &[u8], home: &Path) -> bool {
    if crate::meta::is_seat(bytes, home) {
        return true;
    }
    let Some(overlay) = crate::meta::sole_value(bytes, crate::config::LOCAL_CONFIG_KEY)
        .and_then(|value| std::str::from_utf8(value).ok())
    else {
        return false;
    };
    Path::new(overlay).parent().is_some_and(|recorded| {
        recorded.is_absolute()
            && crate::meta::is_seat(bytes, recorded)
            && crate::doors::same_path(recorded, home)
    })
}

type Destination = (PathBuf, Option<store::binding::Scope>);

impl Journal<'_> {
    pub(super) fn owner_target(&self) -> Option<Destination> {
        let name = crate::orchestrator::ORCHESTRATOR_SESSION;
        if self.session == name {
            return None;
        }
        let home = Roots::home_of(self.meta_dir)?;
        let dir = Roots::under(home).sessions().join(name);
        let pin = store::binding::peer(&dir);
        if store::binding::same_watch_origin(&dir) {
            return None;
        }
        let bytes = crate::meta::read_bytes(&dir).ok()?;
        (owner_seat(&bytes, home) && crate::restore::notice_session_running(&dir, name))
            .then_some((dir, pin))
    }

    /// Keep the original reference in the source fold. Distinguish the same
    /// slot and time in different sessions at the shared destination.
    fn forward(
        &self,
        target: &Path,
        reference: &str,
        message: &str,
        prior: usize,
        terminal: bool,
    ) -> Result<(), String> {
        let id = {
            let (real, _publication) =
                store::binding::local(self.meta_dir).map_err(|why| why.to_string())?;
            crate::meta::session_id_in(&real)
        };
        let source = if id.is_empty() { self.session } else { &id };
        let key = format!("owner:{source}:{prior}:{reference}");
        let text = if message.starts_with(&format!("@{}:", self.session)) {
            message.to_owned()
        } else if let Some(first) = reference
            .strip_prefix("held-prompt:")
            .and_then(|key| key.rsplit_once(':'))
            .and_then(|(_, epoch)| epoch.parse().ok())
        {
            format!(
                "@{} since {} — {message}",
                self.session,
                Timestamp::from_epoch(first)
            )
        } else {
            format!("@{} — {message}", self.session)
        };
        // A cycle can retry without waiting. A leg gets the journal's
        // existing append budget on its only chance to reach the owner.
        let journal = store::open(target);
        let held = if terminal && !store::binding::watching() {
            journal.hold_events()
        } else {
            journal.hold_events_for(std::time::Duration::ZERO)
        }
        .map_err(|why| why.to_string())?;
        let events = login::ledger(held.read())?;
        if let Some(line) = new_chat(&events, &key, &text, Timestamp::now()) {
            held.append_event(&line).map_err(|why| why.to_string())?;
        }
        Ok(())
    }

    /// Check the episode under the originating journal lock. A failed
    /// delivery earns no receipt, so the next observation can try again.
    pub(super) fn tell_if(
        &self,
        reference: &str,
        message: &str,
        err: &mut impl Write,
        owed: impl FnOnce(&[Event]) -> bool,
    ) -> crate::error::Result<()> {
        self.route(reference, message, err, false, owed)
    }

    fn route(
        &self,
        reference: &str,
        message: &str,
        err: &mut impl Write,
        terminal: bool,
        owed: impl FnOnce(&[Event]) -> bool,
    ) -> crate::error::Result<()> {
        let target = self.owner_target();
        let decided = store::open(self.meta_dir).append_event_decided(|read| {
            let events = login::ledger(read).map_err(Some)?;
            if !owed(&events) {
                return Err(None);
            }
            if let Some((dir, _pin)) = target {
                let prior = events
                    .iter()
                    .filter(|row| told_of(row) == Some(reference))
                    .count();
                match self.forward(&dir, reference, message, prior, terminal) {
                    Ok(()) => {
                        return Ok(self.referring_line(
                            "owner-receipt",
                            ("", ""),
                            reference,
                            "owner told",
                        ));
                    }
                    Err(why) if !terminal => return Err(Some(why)),
                    Err(_) => {}
                }
            }
            Ok(self.referring_line("chat", ("", ""), reference, message))
        });
        let why = match decided {
            Ok(Ok(()) | Err(None)) => return Ok(()),
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        writeln!(
            err,
            "ae: watchdog: owner notice under {reference} not recorded: {why}"
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_destination_chat_can_repair_a_missing_source_receipt() {
        let key = "owner:port:0:box-1";
        let now = Timestamp::from_epoch(1_750_000_000);
        let line = new_chat(&[], key, "check the pane", now).expect("first delivery");
        let standing = [Event::parse_line(line.trim_end()).expect("destination chat")];
        assert!(new_chat(&standing, key, "check the pane", now).is_none());
        assert!(new_chat(&standing, "owner:port:0:box-2", "check the pane", now).is_some());
    }
}
