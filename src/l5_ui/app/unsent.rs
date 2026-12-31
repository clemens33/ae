//! An unsent app composer owns a different lifetime hold from delivery.
//! A takeover releases the former even while the latter is waiting.

use super::{App, Duration, Effect, Input, Instant, Path, submit, terminal_text};
use crate::store::DraftRecord;
use std::io::Write;

pub(super) struct Draft {
    file: Result<DraftRecord, String>,
    pub(super) written: bool,
    due: Option<Instant>,
}

impl Draft {
    /// Whether the last change is in this draft's file.
    fn saved(&self) -> bool {
        self.written && self.due.is_none()
    }

    pub(super) fn new(writer: &DraftRecord) -> Self {
        let open = || {
            let dir = writer.dir().ok_or("no draft directory")?;
            let file = DraftRecord::open(&dir, &crate::launch::generate_uuid())
                .map_err(|why| why.to_string())?;
            if file.incarnation() != writer.incarnation() {
                return Err("the session changed".to_owned());
            }
            Ok(file)
        };
        Self {
            file: open(),
            written: false,
            due: None,
        }
    }

    pub(super) fn discard(self) {
        if let Ok(file) = self.file {
            let _ = file.discard_checkpoint();
        }
    }

    pub(super) fn follow(&mut self, dir: &Path) {
        if let Ok(file) = &mut self.file {
            let _ = file.follow(dir);
        }
    }

    pub(super) fn restore(
        &mut self,
        input: &mut Input,
        writer: &DraftRecord,
        found: submit::Found,
        how: &str,
    ) -> Vec<Effect> {
        let submit::Found::Unsent(claim) = found else {
            return input.restore_found(found, how);
        };
        let moved = self
            .file
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|file| writer.separate(&claim, file).map_err(|why| why.to_string()));
        match moved {
            Ok(()) => {
                self.written = true;
                input.resume_unsent(&claim.bytes)
            }
            Err(why) => vec![Effect::Print(format!(
                "could not restore the unsent text: {why}"
            ))],
        }
    }

    /// A returned delivery already has its own durable waiting record.
    /// Keep a claimed edit there too, under the same consumption proof.
    fn save(
        &mut self,
        input: &mut Input,
        recovery: &submit::Recovery,
        wait: Duration,
    ) -> Result<(), String> {
        let plain = input.plain_draft();
        let keep = !input.empty_or_shell();
        if plain && !keep && !self.written {
            return Ok(());
        }
        let file = self.file.as_ref().map_err(Clone::clone)?;
        self.written = recovery.checkpoint(file, input, wait)?;
        Ok(())
    }
}

impl App {
    /// Debounce typing per session. A clear, a shell command or a send
    /// removes the last saved copy before another effect can carry it.
    pub(super) fn draft_changed(&mut self) {
        let Some(key) = self.writer.as_ref().map(super::Binding::key) else {
            return;
        };
        // A send may race one short write by the queue.
        self.change_at(&key, Duration::from_millis(200));
    }

    pub(super) fn draft_at(&mut self, key: &(String, String)) {
        self.change_at(key, Duration::ZERO);
    }

    fn change_at(&mut self, key: &(String, String), wait: Duration) {
        let Some(input) = self.inputs.get_mut(key) else {
            return;
        };
        let Some(draft) = self.unsent.get_mut(key) else {
            return;
        };
        let now = Instant::now();
        draft.due = Some(now + Duration::from_secs(2));
        if input.empty_or_shell() && (draft.written || !input.plain_draft()) {
            match draft.save(input, &self.recovery, wait) {
                Ok(()) => draft.due = None,
                Err(why) => {
                    self.flash = Some((format!("could not remove the saved text: {why}"), now));
                }
            }
        }
    }

    pub(super) fn save_due(&mut self, now: Instant) {
        for (key, saved) in &mut self.unsent {
            if saved.due.is_some_and(|at| at <= now)
                && let Some(input) = self.inputs.get_mut(key)
            {
                saved.due = None;
                if saved.save(input, &self.recovery, Duration::ZERO).is_err() {
                    saved.due = Some(now + Duration::from_secs(2));
                }
            }
        }
    }

    /// Whether every unsent draft of this app is already in a file.
    pub(super) fn drafts_kept(&self) -> bool {
        let mut open = self
            .inputs
            .iter()
            .filter(|(_, input)| !input.draft().is_empty());
        open.all(|(key, input)| {
            let saved = self.unsent.get(key).is_some_and(Draft::saved);
            input.draft_on_disk() || (saved && !input.unsent().starts_with(b"!"))
        })
    }

    /// End the composer holds before acknowledging a takeover, independently
    /// of the lifetime of the delivery queue.
    pub(super) fn keep_unsent(&mut self, err: &mut impl Write) {
        for (key, mut saved) in std::mem::take(&mut self.unsent) {
            let Some(input) = self.inputs.get_mut(&key) else {
                continue;
            };
            let name = &key.0;
            let words = match saved.save(input, &self.recovery, Duration::ZERO) {
                Err(why) => format!("could not keep the unsent text for {name}: {why}"),
                Ok(()) if input.unsent().starts_with(b"!") => {
                    format!("the ! line for {name} was not kept")
                }
                Ok(()) if !input.draft().is_empty() => {
                    format!("unsent text kept for {name}; Enter in its chat brings it back")
                }
                Ok(()) => String::new(),
            };
            if !words.is_empty() {
                let _ = writeln!(err, "ae app: {}", terminal_text(&words));
            }
            if !saved.written
                && let Ok(file) = saved.file
            {
                file.release_empty();
            }
        }
    }
}
