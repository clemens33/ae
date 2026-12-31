//! The flight: the staged copy shipped, the asks queued and in flight, their outcome words and the settle at quit.

use super::{
    App, Binding, Cell, Duration, Effect, FLASH_WINDOW, File, Instant, Item, Key, Kind, LeaseFile,
    MouseKind, NOTICES, ORCH, QUIT_WINDOW, Reading, RoleRoute, Stage, Timestamp, Write, console,
    lines_word, select, shell, submit, term, terminal_text, transport, upgrade,
};
use crate::clipboard;

pub(super) struct Running {
    key: (String, String),
    line: String,
    watch: transport::ShellWatch,
}

fn shell_report(line: &str, result: &std::process::Output) -> String {
    use std::fmt::Write as _;
    let state = match result.status.code() {
        Some(0) => "done".to_owned(),
        Some(code) => format!("failed (exit {code})"),
        None => "failed (signal)".to_owned(),
    };
    let mut report = format!("! {line} - {state}");
    let cap = usize::try_from(transport::SHELL_LIMIT).unwrap_or(usize::MAX);
    let bytes = &result.stdout[..result.stdout.len().min(cap)];
    let output = String::from_utf8_lossy(bytes);
    let mut lines = output.lines();
    if output.is_empty() {
        report.push_str("\nno output");
    }
    for row in lines.by_ref().take(20) {
        let _ = write!(report, "\n{}", terminal_text(row));
    }
    if lines.next().is_some() || result.stdout.len() > cap {
        report.push_str("\n… more output not shown");
    }
    report
}

/// An ask the input produced, held until the frame that names its target is
/// drawn: the entry that wrote it and the line, for a writer that ended.
pub(super) struct Queued {
    pub(super) key: (String, String),
    pub(super) entry: u64,
    pub(super) raw: Vec<u8>,
    pub(super) seat: String,
    pub(super) body: String,
    pub(super) about: String,
    /// The quiet lane note for a line routed away from the lead.
    pub(super) note: Option<String>,
    pub(super) redirect: Option<RoleRoute>,
    /// The recovered draft and kept records the entered words carried.
    pub(super) provenance: console::queue::Provenance,
}

/// A line this app handed to its queue, until it leaves the queue.
pub(super) struct Flight {
    seat: String,
    /// The session the line went to.
    about: String,
    /// The composer that sent it: its words come back there.
    key: (String, String),
    /// It went to the orchestrator: what became of it is said at its origin.
    redirected: bool,
    /// The quiet lane note for a line routed away from the lead.
    note: Option<String>,
}

/// How long the end of the app waits for its waiting messages: the queue's
/// own quit deadline, and the moment its fallback takes.
pub(super) const FLIGHT_QUIT_BOUND: Duration = Duration::from_secs(35);

/// An ask's outcome word, shown until the lane holds the ask itself.
pub(super) struct Settling {
    pub(super) at: Instant,
    pub(super) id: String,
    pub(super) word: String,
    /// The session the ask went to: its hint row shows the word, and for the
    /// panel's ask so does the hint row while the chat stands under a topic.
    pub(super) about: String,
}

impl App {
    /// A landed ask has lost its seat until the lane catches up. For lines
    /// still waiting, prefer the newest destination, including redirects.
    pub(super) fn pending_allows(&self, session: &str, items: &[Item], seat: &str) -> bool {
        if let Some(done) = self.settling.as_ref().filter(|done| done.about == session)
            && !items.iter().any(|item| {
                matches!(&item.kind, Kind::Asked { id, .. } | Kind::NotDelivered { id, .. }
                    if id == &done.id)
            })
        {
            return false;
        }
        let staged = self.queued.iter().rev().find(|q| {
            let (name, id) = q
                .redirect
                .as_ref()
                .map_or((&q.about, &q.key.1), |route| (&route.name, &route.uuid));
            name == session && self.ids.get(session) == Some(id)
        });
        if let Some(line) = staged {
            return line.seat == seat;
        }
        self.sends
            .values()
            .rev()
            // A redirected hand retains only the writer's UUID.
            .find(|flight| {
                flight.about == session
                    && (flight.redirected || self.ids.get(session) == Some(&flight.key.1))
            })
            .is_none_or(|flight| flight.seat == seat)
    }

    /// Where this app's pane sits, as a writer lease's holder record;
    /// outside tmux, or when tmux or the grammar refuses, the record is empty.
    fn holder_record(&self) -> Vec<u8> {
        let place = (self.server.as_ref().zip(self.pane.as_deref()))
            .and_then(|(server, pane)| transport::observe_pane_place(server, pane));
        let record = place.and_then(|(session, window)| console::holder::encode(&session, &window));
        record.unwrap_or_default()
    }

    /// Record where this app's pane sits in the lease a submit just took.
    fn note_holder(&self, lease: &File) {
        let _ = crate::store::SessionStore::console_writer_note(lease, &self.holder_record());
    }

    /// Send `text` to the tmux buffer and to the terminal clipboard of the
    /// client showing this app; the words say what reached where. `count` is
    /// how the text is named. Outside tmux there is no client to name: the
    /// loop writes the text to the terminal itself.
    pub(super) fn ship(&mut self, text: &str, count: &str) -> String {
        match self.server.as_ref().zip(self.pane.as_deref()) {
            Some((server, pane)) => clipboard::ship_tmux(server, pane, "app", text, count),
            None => clipboard::stage_text(&mut self.clip, text, count),
        }
    }

    fn copy_draft(&mut self, text: &str) {
        let line = if text.is_empty() {
            clipboard::EMPTY_DRAFT.to_owned()
        } else {
            self.ship(text, &lines_word(text))
        };
        self.flash = Some((line, Instant::now()));
    }

    /// The hint-row line now, loudest first: a quit that waits, an ask on
    /// its way, an armed key, a refused paste, an outcome the lane has not
    /// caught up with or a topic's chat may not draw, another installed core.
    pub(super) fn note(&self) -> Option<String> {
        // `quit_done` keeps a waiting quit's words in the flash.
        if self.quitting
            && let Some((line, _)) = &self.flash
        {
            return Some(line.clone());
        }
        let queued = self.queued.first().map(|ask| ask.seat.clone());
        let handed = || {
            let hand = self.unanswered?;
            self.sends.get(&hand).map(|flight| flight.seat.clone())
        };
        let flying = || self.recovery.queued()?.sending();
        let sending = queued
            .or_else(handed)
            .or_else(flying)
            .map(|seat| format!("sending to {seat}…"));
        sending
            .or_else(|| self.armed.as_ref().map(|armed| armed.what.line()))
            .or_else(|| self.flash.as_ref().map(|(line, _)| line.clone()))
            .or_else(|| {
                let settling = self.settling.as_ref();
                // An ask that tags no selected topic shows in no row of that
                // topic's chat: its outcome is said here as well.
                let here = |s: &&Settling| {
                    self.model.selected() == Some(s.about.as_str())
                        || (s.about == ORCH && self.topic_filter().is_some())
                };
                settling.filter(here).map(|settling| settling.word.clone())
            })
            .or_else(|| {
                let failed = self.failed.as_ref();
                self.upgrade
                    .as_ref()
                    .map(|seen| upgrade::hint(seen, failed))
            })
    }

    /// What holds a restart back now: any draft, not only the writer's —
    /// one kept in memory after Esc is lost too.
    pub(super) fn blocker(&self, now: Instant) -> Option<upgrade::Blocker> {
        upgrade::restart_blocker(
            self.inputs.values().any(|input| !input.draft().is_empty()),
            !self.shells.is_empty()
                || !self.queued.is_empty()
                || self
                    .recovery
                    .queued()
                    .is_some_and(console::queue::Queue::busy),
            !self.deferred.is_empty(),
            self.composing(),
            self.held.is_some(),
            self.model.settings_open()
                || self.model.peek_open()
                || self.model.reader_open()
                || self.modal.is_some(),
            self.model.turn().is_some(),
            self.armed.is_some(),
            self.last_input,
            now,
        )
    }

    pub(super) fn can_restart(&self, now: Instant) -> bool {
        self.blocker(now).is_none() && self.clip.is_none() && !self.holds_lane()
    }

    /// The restart due now: another core is installed, this app may restart
    /// into it, no exec into it has failed, and nothing holds it back.
    pub(super) fn restart_due(&self, now: Instant) -> Option<(String, upgrade::Via)> {
        let upgrade = self.upgrade.as_ref()?;
        let restart = upgrade.restart.as_ref().ok()?;
        let tried = (self.failed.as_ref()).is_some_and(|(version, _)| *version == upgrade.version);
        (!tried && self.can_restart(now)).then(|| (upgrade.version.clone(), restart.clone()))
    }

    /// End what `now` outlived: whether any line went away.
    pub(super) fn lapse(&mut self, now: Instant) -> bool {
        let over = |at: Instant, window| now.saturating_duration_since(at) > window;
        let armed = self.armed.take_if(|a| over(a.at, QUIT_WINDOW)).is_some();
        let flash = (self.flash.take_if(|(_, at)| over(*at, FLASH_WINDOW))).is_some();
        let word = (self.settling.take_if(|s| over(s.at, FLASH_WINDOW))).is_some();
        // The open panel's capture ages: one redraw for each new second.
        let aged = self.model.peek_open()
            && self.peek.at.is_some()
            && self.peek.painted != Some(self.peek.age(now));
        armed | flash | word | aged | self.finished_shells()
    }

    /// A wheel notch landing past a bound the last frame has not proven the
    /// top — page keys may have asked further back — waits for the next
    /// frame rather than stopping short at it. A viewed seat owns its wheel
    /// at once: the chat the bounds describe is hidden, so its bound waits
    /// for nothing.
    pub(super) fn unbounded(&self, key: &Key) -> bool {
        if self.model.peek_open() || self.model.reader_open() {
            return false;
        }
        let Key::Mouse(mouse) = key else {
            return false;
        };
        matches!(mouse.kind, MouseKind::WheelUp | MouseKind::WheelDown)
            && self.modal.is_none()
            && self.layout.in_chat(*mouse)
            && !self.layout.complete
            && self.model.wheel_passes(
                mouse.kind == MouseKind::WheelUp,
                self.layout.page_rows,
                self.layout.max_scroll,
            )
    }

    /// What the loop owes after a frame: the staged copy shipped and a hint
    /// the frame had no room to draw. Whether another frame is due.
    pub(super) fn shipped(&mut self) -> bool {
        self.ship_staged() || std::mem::take(&mut self.again)
    }

    /// A frame's debts, settled together: the copy it shipped and the asks
    /// that waited for it. Neither skips the other; whether a frame is due.
    pub(super) fn owed(&mut self) -> bool {
        self.inputs.values_mut().for_each(crate::clipboard::sweep);
        self.shipped()
            | self.deliver()
            | self.land()
            | self.unpark()
            | self.image_ready()
            | self.dictation_heard()
    }

    pub(super) fn image_ready(&mut self) -> bool {
        let token = self.writer.as_ref().map(|w| (w.key(), w.entry));
        let Some(answer) = crate::clipboard::poll(&mut self.clipboard, token.as_ref()) else {
            return false;
        };
        if self.owns(&Cell::default()).is_err() {
            return false;
        }
        let input = token.and_then(|(key, _)| self.inputs.get_mut(&key));
        if let Some(input) = input {
            match clipboard::finish(input, answer) {
                Ok(()) => {
                    self.clear_composer_selection();
                    if let Some(entry) = &mut self.entered {
                        entry.history = None;
                    }
                    self.draft_changed();
                }
                Err(why) => self.refuse_paste(&why),
            }
            self.show();
        }
        true
    }

    /// Ship the copy the last frame highlighted, now that it is written: the
    /// text goes the way `y` sends a turn. Whether it said anything.
    pub(super) fn ship_staged(&mut self) -> bool {
        let Some(held) = self.select.as_mut() else {
            return false;
        };
        let panel_composer = self.select_on_panel && held.sel.panel() == select::Panel::Composer;
        let Stage::Ready(text) = &mut held.stage else {
            return false;
        };
        let text = std::mem::take(text);
        held.stage = Stage::None;
        let line = if text.trim().is_empty() {
            "nothing to copy: the selection is blank".to_owned()
        } else {
            self.ship(&text, &lines_word(&text))
        };
        let flash = Some((line, Instant::now()));
        if panel_composer {
            self.in_panel(|app| app.flash = flash);
        } else {
            self.flash = flash;
        }
        true
    }

    /// Carry out what the input asked for; each outcome is shown at once.
    pub(super) fn effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            // A writer's session is always the selection.
            let about = self.model.selected().or(self.home.as_deref());
            let about = about.unwrap_or_default().to_owned();
            let line = match effect {
                Effect::DiscardDraft => {
                    let result = self.owns(&Cell::default()).and_then(|()| {
                        let writer = self.writer.as_ref().ok_or("not writing")?;
                        self.recovery
                            .record(writer.console.dir())?
                            .clear()
                            .map_err(|why| why.to_string())
                    });
                    match result {
                        Ok(()) => {
                            if let Some(input) = self
                                .writer
                                .as_ref()
                                .and_then(|w| self.inputs.get_mut(&w.key()))
                            {
                                input.discarded();
                            }
                            self.recount();
                            "kept line discarded".to_owned()
                        }
                        Err(why) => format!("refused: {why}"),
                    }
                }
                Effect::ImagePaste => {
                    if self.owns(&Cell::default()).is_ok()
                        && let Some(w) = &self.writer
                    {
                        crate::clipboard::start(
                            &mut self.clipboard,
                            (w.key(), w.entry),
                            w.console.dir().to_owned(),
                        );
                    }
                    continue;
                }
                Effect::Print(line) if line == crate::console::input::HELP => {
                    self.open_settings();
                    self.model
                        .show_settings_tab(super::model::SettingsTab::Keys);
                    continue;
                }
                Effect::Print(line) => line,
                Effect::Copy(text) => {
                    self.copy_draft(&text);
                    continue;
                }
                Effect::Ask { raw, seat, body } => {
                    if self.queue_ask(&about, raw, seat, body) {
                        continue;
                    }
                    "refused: not writing".to_owned()
                }
                Effect::Redirect { raw, body } => {
                    if self.queue_redirect(&about, raw, body) {
                        continue;
                    }
                    "refused: the orchestrator target is unproven".to_owned()
                }
                effect @ (Effect::Close(_)
                | Effect::Quit
                | Effect::Retry(_)
                | Effect::Confirm { .. }) => match self.waiting_effect(effect) {
                    Some(line) => line,
                    None => continue,
                },
                Effect::Open(seat) => match self.open_written(&seat) {
                    Some(line) => line,
                    None => continue,
                },
                Effect::Shell { raw, line } => {
                    let lost = Cell::default();
                    match self.owns(&lost) {
                        Ok(()) => self.shell_written(&raw, &line),
                        Err(why) => {
                            self.unproven(lost, &raw);
                            format!("refused: {why}")
                        }
                    }
                }
                Effect::More(_) => {
                    "refused: /more is the tmux chat's; click or press Enter on the fold line"
                        .to_owned()
                }
                Effect::Board => "refused: /board is the tmux chat's".to_owned(),
                Effect::BoardBacklog => "refused: /board backlog is the tmux chat's".to_owned(),
                Effect::Paste(_) | Effect::Lane(_) | Effect::Styled(_) => continue,
            };
            self.notice(&about, line);
        }
        self.show();
    }

    /// `/close`, `/quit`, `/retry` and its confirmation: the waiting queue's
    /// first, then, for a close the queue does not hold, the open asks'. The
    /// line to notice, if any.
    fn waiting_effect(&mut self, effect: Effect) -> Option<String> {
        match effect {
            Effect::Close(id) => {
                let closed = self
                    .recovery
                    .queued()
                    .map(|queue| queue.close(id.as_deref()));
                match closed {
                    Some(console::waiting::Close::Withdrawn(_)) => None,
                    Some(console::waiting::Close::Refused(why)) => Some(format!("refused: {why}")),
                    Some(console::waiting::Close::NotMine) | None => {
                        Some(self.close(id.as_deref()))
                    }
                }
            }
            Effect::Quit => Some(
                "refused: /quit is the tmux chat's; ^C over an empty composer quits".to_owned(),
            ),
            Effect::Retry(id) => match self.recovery.queue().retry(&id) {
                Ok(words) => {
                    if let Some(input) = self.writer_input_mut() {
                        input.arm_retry(id);
                    }
                    self.flash = Some((words, Instant::now()));
                    None
                }
                Err(why) => Some(format!("refused: {why}")),
            },
            Effect::Confirm { id, yes } => {
                self.flash = None;
                Some(match self.recovery.queue().confirm(&id, yes) {
                    Ok(()) if yes => format!("retrying {id}"),
                    Ok(()) => format!("{id} stays paused"),
                    Err(why) => format!("refused: {why}"),
                })
            }
            _ => None,
        }
    }

    /// An ask the writer entered, held until the frame that names its target
    /// is drawn, with what its words carried. Whether a writer took it.
    fn queue_ask(&mut self, about: &str, raw: Vec<u8>, seat: String, body: String) -> bool {
        let Some((key, entry)) = (self.writer.as_ref()).map(|w| (w.key(), w.entry)) else {
            return false;
        };
        let provenance = self
            .writer_input_mut()
            .map(console::input::Input::take_entered)
            .unwrap_or_default();
        let (seat, body, note) = self.routed(about, &raw, seat, body);
        let mut provenance = provenance;
        provenance.cut = self.cut(&seat, None);
        self.queued.push(Queued {
            key,
            entry,
            raw,
            seat,
            body,
            about: about.to_owned(),
            note,
            redirect: None,
            provenance,
        });
        true
    }

    /// The Send cut: the seat bound as the Enter is taken, before the frame
    /// that releases the line to the queue. `None` while nothing writes.
    fn cut(
        &mut self,
        seat: &str,
        redirect: Option<&RoleRoute>,
    ) -> Option<Result<console::queue::Bind, String>> {
        let writer = self.writer.as_ref()?;
        let recipient = redirect.map(RoleRoute::console);
        let console = recipient.as_ref().unwrap_or(&writer.console);
        let dest = Self::dest(console, redirect.cloned());
        #[cfg(test)]
        {
            self.test_carry();
        }
        Some(self.recovery.queue().bind(&dest, seat))
    }

    /// The test's carry, when it set one, carries every line from now on.
    #[cfg(test)]
    fn test_carry(&self) {
        if !std::sync::Arc::ptr_eq(&self.carry, &self.stock) {
            self.recovery.carry_with(std::sync::Arc::clone(&self.carry));
        }
    }

    fn queue_redirect(&mut self, about: &str, raw: Vec<u8>, body: String) -> bool {
        let Some((key, entry)) = self.writer.as_ref().map(|w| (w.key(), w.entry)) else {
            return false;
        };
        let Some(input) = self.writer_input_mut() else {
            return false;
        };
        let provenance = input.take_entered();
        let Some(route) = input.take_redirect() else {
            input.give_back(&raw, provenance);
            return false;
        };
        let mut provenance = provenance;
        provenance.cut = self.cut(route.seat(), Some(&route));
        self.queued.push(Queued {
            key,
            entry,
            raw,
            seat: route.seat().to_owned(),
            body,
            about: about.to_owned(),
            note: None,
            redirect: Some(route),
            provenance,
        });
        true
    }

    /// `!` in the window that writes: the human's own line, run in the
    /// session's work dir — a popup on the client showing this app, or a
    /// detached shell when the app has no tmux pane. A refusal puts the line
    /// back in the writer's composer; nothing is recorded either way.
    fn shell_written(&mut self, raw: &[u8], line: &str) -> String {
        let writer = self.writer.as_ref().ok_or_else(|| "not writing".to_owned());
        let started = writer.and_then(|writer| {
            let dir = writer.console.work_dir()?;
            let place = match (self.pane.as_deref(), self.server.as_ref()) {
                (None, _) => shell::Place::Outside,
                (Some(pane), Some(server)) => shell::Place::Tmux { server, pane },
                (Some(_), None) => return Err("tmux did not answer".to_owned()),
            };
            term::shell(place, &dir, line)
        });
        match started {
            Ok((words, watch)) => {
                if let Some(watch) = watch
                    && let Some(writer) = &self.writer
                {
                    self.shells.push(Running {
                        key: writer.key(),
                        line: line.to_owned(),
                        watch,
                    });
                }
                words
            }
            Err(why) => {
                let key = self.writer.as_ref().map(Binding::key);
                if let Some(input) = key.and_then(|key| self.inputs.get_mut(&key)) {
                    input.put_back(raw);
                }
                shell::refused(line, &why)
            }
        }
    }

    fn finished_shells(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let mut changed = false;
        for running in std::mem::take(&mut self.shells) {
            let words = match running.watch.try_recv() {
                Ok(result) => shell_report(&running.line, &result),
                Err(TryRecvError::Disconnected) => format!("! {} - failed", running.line),
                Err(TryRecvError::Empty) => {
                    self.shells.push(running);
                    continue;
                }
            };
            let (name, id) = running.key;
            if self.id(&name) == id {
                self.notice(&name, words);
                changed = true;
            }
        }
        if changed {
            self.show();
            self.again = true;
        }
        changed
    }

    /// One of ae's own lines about session `name`; each keeps its newest few.
    pub(super) fn notice(&mut self, name: &str, line: String) {
        let item = Item {
            micros: Timestamp::now().epoch().saturating_mul(1_000_000),
            kind: Kind::Said {
                who: "ae".to_owned(),
            },
            body: line,
            record: None,
        };
        self.notices.push((name.to_owned(), item));
        self.noticed = self.noticed.wrapping_add(1);
        let mut of = self.notices.iter().filter(|(of, _)| of == name);
        if of.nth(NOTICES).is_some()
            && let Some(first) = self.notices.iter().position(|(of, _)| of == name)
        {
            self.notices.remove(first);
        }
    }

    /// What the admission re-proves: this window writes, and the incarnation
    /// and lead pair its entry proved are the session's now. A session no
    /// longer proven is kept in `lost`.
    fn owns(&self, lost: &Cell<Option<String>>) -> Result<(), String> {
        let writer = self.writer.as_ref().ok_or("not writing")?;
        let seats = writer.console.seats();
        term::still(&writer.seats, seats).inspect_err(|why| lost.set(Some(why.clone())))
    }

    /// A session the admission no longer proved ends the writing at once,
    /// HELD with `line`, the entry it refused, back in its draft: memory only.
    fn unproven(&mut self, lost: Cell<Option<String>>, line: &[u8]) {
        let Some(why) = lost.into_inner() else {
            return;
        };
        let key = self.writer.as_ref().map(Binding::key);
        self.take(Reading::NotOwner(why), Instant::now());
        if let Some(key) = key
            && let Some(input) = self.inputs.get_mut(&key)
        {
            let _ = input.restore(submit::Draft::Kept(line.to_vec()));
            self.draft_at(&key);
        }
    }

    /// Hand one line to this process's queue: the Send's own proof first —
    /// this window writes, its session and lead pair are the ones its entry
    /// proved, and the destination is still the session named — then the seat
    /// is bound and the line is accepted while its record is saved. A
    /// session no longer proven ends the writing, refused in its words before
    /// anything is written. The words the composer carried go with the line.
    pub(super) fn begin(
        &mut self,
        raw: &[u8],
        seat: &str,
        body: String,
        redirect: Option<&RoleRoute>,
    ) -> Result<console::queue::Hand, String> {
        let carried = std::mem::take(&mut self.handing);
        let Some(writer) = &self.writer else {
            return Err("refused: not writing".to_owned());
        };
        let recipient = redirect.map(RoleRoute::console);
        let (console, lost) = (
            recipient.as_ref().unwrap_or(&writer.console),
            Cell::default(),
        );
        let proven = self.owns(&lost).and_then(|()| {
            if let Some(route) = redirect {
                return route.verify(console);
            }
            let name = console.name();
            let routed = crate::tracked::named_server(console.dir(), name, name);
            let routed = routed.map(drop).map_err(|why| why.message());
            routed.inspect_err(|why| lost.set(Some(why.clone())))
        });
        // Another window holding the lease only makes the line wait.
        let proven = proven.and_then(|()| term::lease_usable(console));
        let dest = Self::dest(console, redirect.cloned());
        let owner = console::queue::Owner::App {
            pair: writer.seats.clone(),
            source: Self::dest(&writer.console, None),
            holder: self.holder_record(),
        };
        let source = writer.console.dir().to_path_buf();
        if let Err(why) = proven {
            self.handing = carried;
            self.unproven(lost, raw);
            return Err(format!("refused: {why}"));
        }
        // The composer record takes this process's claims and a quit's
        // unsaved line.
        if let Err(why) = self.recovery.record(&source) {
            self.handing = carried;
            return Err(format!("refused: {why}"));
        }
        #[cfg(test)]
        {
            self.test_carry();
        }
        let line = console::queue::Line {
            raw: raw.to_vec(),
            seat: seat.to_owned(),
            body,
            dest,
            owner,
            provenance: carried.clone(),
        };
        let handed = self.recovery.queue().send(line, Instant::now());
        handed.inspect_err(|_| self.handing = carried)
    }

    /// `console`'s session as a line's destination.
    fn dest(console: &console::Console, redirect: Option<RoleRoute>) -> console::queue::Dest {
        console::queue::Dest {
            dir: console.dir().to_path_buf(),
            session: console.name().to_owned(),
            uuid: console.uuid().to_owned(),
            redirect,
        }
    }

    /// What this process's queue said since: each line that left it lands
    /// here — its words, and a line given back into the composer that sent
    /// it — and the waiting rows are redrawn when they changed. Whether
    /// anything did.
    pub(super) fn land(&mut self) -> bool {
        let Some(queue) = self.recovery.queued() else {
            return false;
        };
        let answers = queue.answers();
        let rows = queue.rows();
        let mut landed = false;
        if rows != self.rows {
            self.rows = rows;
            self.row_sessions = queue.row_sessions();
            self.noticed = self.noticed.wrapping_add(1);
            landed = true;
        }
        for answer in answers {
            landed = true;
            let about = match &answer {
                console::queue::Answer::Queued { hand, .. }
                | console::queue::Answer::Kept { hand, .. }
                | console::queue::Answer::Unsaved { hand, .. }
                | console::queue::Answer::Paused { hand, .. } => Some(*hand),
                console::queue::Answer::Consumed { .. } | console::queue::Answer::Settled(_) => {
                    None
                }
            };
            if about.is_some() && about == self.unanswered {
                self.unanswered = None;
            }
            match answer {
                console::queue::Answer::Queued { .. } | console::queue::Answer::Kept { .. } => {}
                console::queue::Answer::Unsaved { hand, why, .. } => {
                    let about = self.sends.get(&hand).map(|flight| flight.about.clone());
                    self.notice(&about.unwrap_or_default(), why);
                }
                console::queue::Answer::Paused { hand, seat, why } => {
                    // Its attempt ended: a paused line keeps its row and its
                    // send, for /close or /retry.
                    if self.flight == Some(hand) {
                        self.flight = None;
                    }
                    let about = self.sends.get(&hand).map(|flight| flight.about.clone());
                    let check = format!("check {seat} pane (Agents: n/p, oo opens a seat)");
                    let line = console::input::unrecorded_line(&why, &check);
                    self.notice(&about.unwrap_or_default(), line);
                }
                console::queue::Answer::Consumed { dir } => {
                    let key = (self.writer.as_ref())
                        .filter(|writer| writer.console.dir() == dir)
                        .map(Binding::key);
                    if let Some(key) = key {
                        self.offer_next(&key, false);
                    }
                }
                console::queue::Answer::Settled(done) => self.returned(done),
            }
        }
        if landed {
            self.show();
        }
        landed
    }

    /// The lines that left the queue together, in Send order: each composer
    /// gets its returned lines back as one restore, then each line's words.
    fn returned(&mut self, mut done: Vec<console::queue::Done>) {
        let mut backs: Vec<((String, String), Vec<console::queue::Back>)> = Vec::new();
        for done in &mut done {
            let key = self.sends.get(&done.hand).map(|flight| flight.key.clone());
            if let (Some(key), Some(back)) = (key, done.back.take()) {
                match backs.iter_mut().find(|(at, _)| *at == key) {
                    Some((_, lines)) => lines.push(back),
                    None => backs.push((key, vec![back])),
                }
            }
        }
        for (key, lines) in backs {
            if let Some((raw, carried)) = console::queue::gathered(lines)
                && let Some(input) = self.inputs.get_mut(&key)
            {
                input.give_back(&raw, carried);
                self.draft_at(&key);
            }
        }
        for done in done {
            self.landed(done);
        }
    }

    /// One line that left the queue.
    fn landed(&mut self, done: console::queue::Done) {
        let Some(flight) = self.sends.remove(&done.hand) else {
            return;
        };
        if self.flight == Some(done.hand) {
            self.flight = None;
        }
        if self.unanswered == Some(done.hand) {
            self.unanswered = None;
        }
        if !done.sent {
            let (origin, said) = if flight.redirected {
                (flight.key.0, format!("{} · {}", flight.about, done.words))
            } else {
                (flight.about, done.words)
            };
            self.notice(&origin, said);
            return;
        }
        if flight.redirected {
            self.notice(&flight.key.0, format!("{} · sent", flight.about));
        }
        let outcome = submit::Outcome::Sent(done.id.clone(), None);
        let mut lines = self.settle(done.id, &flight.seat, &flight.about, outcome);
        lines.splice(0..0, flight.note);
        for line in lines {
            self.notice(&flight.about, line);
        }
        self.reread_target(&flight.about);
        self.offer_next(&flight.key, false);
    }

    /// After a verified Send, the next recovered draft of the composer that
    /// sent it, offered when that composer is empty and offers nothing. `asked`
    /// (a discard or an empty Enter) makes an unsent text an offer first, too.
    pub(super) fn offer_next(&mut self, key: &(String, String), asked: bool) {
        let writes = self.writer.as_ref().is_some_and(|w| w.key() == *key);
        let dir = self.writer.as_ref().map(|w| w.console.dir().to_path_buf());
        let Some(dir) = dir.filter(|_| writes) else {
            return;
        };
        let idle = self
            .inputs
            .get(key)
            .is_some_and(|input| !input.offering() && input.draft().is_empty());
        if !idle {
            return;
        }
        let Ok(record) = self.recovery.record(&dir) else {
            return;
        };
        let found = submit::find(&record);
        if matches!(found, submit::Found::Claimed(_) | submit::Found::Unsent(_))
            && let Some(input) = self.inputs.get_mut(key)
            && let Some(saved) = self.unsent.get_mut(key)
        {
            let shown = match found {
                submit::Found::Unsent(claim) if asked => input.offer_claim(claim, ""),
                found => saved.restore(input, &record, found, "(Agents: n/p, oo opens a seat)"),
            };
            self.effects(shown);
            self.recount();
        }
    }

    /// Count the writer's lines after its claim or discard; unknown draws none.
    pub(super) fn recount(&mut self) {
        if let Some(writer) = &self.writer {
            let count = crate::lifecycle::waiting_lines(writer.console.dir()).unwrap_or(0);
            self.waiting.insert(writer.key().0, (Instant::now(), count));
        }
    }

    /// Keep the newest count: a claim made here outdates an older read.
    pub(super) fn counted(&mut self, name: String, at: Instant, count: usize) {
        let kept = self.waiting.entry(name).or_insert((at, count));
        *kept = (*kept).max((at, count));
    }

    /// The end of the app: its waiting messages stop, and it waits for those
    /// being saved or delivered at most `bound`, telling the human what is
    /// awaited and what stays for the next start.
    pub(super) fn finish_flight(
        &mut self,
        err: &mut impl Write,
        bound: Duration,
    ) -> std::io::Result<()> {
        let Some(queue) = self.recovery.queued() else {
            return Ok(());
        };
        if !queue.busy() && !self.quitting {
            return Ok(());
        }
        let start = Instant::now();
        queue.quit_pressed(start);
        let flying = queue.sending().map(|seat| terminal_text(&seat));
        if let Some(seat) = &flying {
            writeln!(
                err,
                "ae app: finishing the delivery to {seat} (^C stops it)"
            )?;
        }
        let mut said: Option<String> = None;
        loop {
            let now = Instant::now();
            let words = match queue.leaving(now, self.composers_free()) {
                Some(console::queue::Leave::Exit(words)) => {
                    if !words.is_empty() {
                        writeln!(err, "ae app: {}", terminal_text(&words))?;
                    }
                    return Ok(());
                }
                Some(console::queue::Leave::Stay(words)) => words,
                None => return Ok(()),
            };
            if now.saturating_duration_since(start) >= bound {
                if let Some(seat) = flying.as_ref().filter(|_| queue.sending().is_some()) {
                    let secs = bound.as_secs_f32();
                    writeln!(
                        err,
                        "ae app: the delivery to {seat} was not over in {secs}s"
                    )?;
                }
                writeln!(err, "ae app: {}", terminal_text(&words))?;
                return Ok(());
            }
            if words.starts_with("not quitting") {
                // The end cannot stay: the second quit keeps what it can.
                queue.quit_pressed(now);
            }
            if said.as_ref() != Some(&words) {
                writeln!(err, "ae app: {}", terminal_text(&words))?;
                said = Some(words);
            }
            // Whatever the queue says next is a reason to look again.
            let _ = queue.wait_answer(now + Duration::from_millis(100));
        }
    }

    /// A quit asked while messages wait: the first stops every new Send and
    /// waits, a later one is the second quit. Whether the app stays for now.
    pub(super) fn quit_waits(&mut self, now: Instant) -> bool {
        let Some(queue) = self.recovery.queued() else {
            return false;
        };
        if !queue.busy() && !self.quitting {
            return false;
        }
        queue.quit_pressed(now);
        self.quitting = true;
        !self.quit_done(now)
    }

    /// Whether every composer of this app is empty and carries nothing: only
    /// then may a quit keep an unsaved line in a composer record.
    fn composers_free(&self) -> bool {
        self.inputs
            .values()
            .all(console::input::Input::composer_free)
    }

    /// Whether a quit that waited may leave now; its words while it stays.
    pub(super) fn quit_done(&mut self, now: Instant) -> bool {
        if !self.quitting {
            return false;
        }
        let Some(queue) = self.recovery.queued() else {
            return true;
        };
        match queue.leaving(now, self.composers_free()) {
            Some(console::queue::Leave::Stay(words)) => {
                // Changed words need a frame: no queue answer may come to draw them.
                if self.flash.as_ref().is_none_or(|(line, _)| *line != words) {
                    self.again = true;
                }
                self.flash = Some((words, now));
                false
            }
            Some(console::queue::Leave::Exit(_)) | None => true,
        }
    }

    /// Deliver the queued asks, after the frame that named their target. Each
    /// is re-proven first: a writer that ended since asks nothing and its
    /// line goes back to the draft in memory. A proven line is handed to the
    /// queue, which carries it off the loop's thread; what becomes of it
    /// lands in [`App::land`]. Whether any ran.
    pub(super) fn deliver(&mut self) -> bool {
        let queued = std::mem::take(&mut self.queued);
        let ran = !queued.is_empty();
        for q in queued {
            let destination = q.redirect.as_ref().map_or(&q.about, |route| &route.name);
            let destination = destination.clone();
            let live = (self.writer.as_ref()).is_some_and(|writer| writer.entry == q.entry);
            let told = if live {
                self.handing = q.provenance;
                match self.begin(&q.raw, &q.seat, q.body, q.redirect.as_ref()) {
                    Ok(hand) => {
                        if self.panel_entry(&q.key) {
                            self.in_panel(|app| app.model.newest());
                        } else if self.model.selected() == Some(q.key.0.as_str()) {
                            let _ = self.model.newest();
                        }
                        (self.flight, self.unanswered) = (Some(hand), Some(hand));
                        // Said once the queue has the line, and not only once it is sent:
                        // a seat at its limit takes it much later.
                        let own = q.redirect.is_none().then_some(q.about.as_str());
                        let waits = own.and_then(|to| self.entry(to)?.limit_note(&q.seat));
                        self.sends.insert(
                            hand,
                            Flight {
                                seat: q.seat,
                                about: destination,
                                key: q.key,
                                redirected: q.redirect.is_some(),
                                note: q.note.filter(|_| waits.is_none()),
                            },
                        );
                        waits.into_iter().collect()
                    }
                    Err(refused) => {
                        // A writer the refusal ended got its line back from `unproven`; the
                        // one still writing gets it here. A newer writer is not touched.
                        let carried = std::mem::take(&mut self.handing);
                        let live = (self.writer.as_ref()).is_some_and(|w| w.entry == q.entry);
                        if let Some(input) = self.inputs.get_mut(&q.key).filter(|_| live) {
                            input.give_back(&q.raw, carried);
                            self.draft_at(&q.key);
                        }
                        let said = q.redirect.as_ref().map_or(refused.clone(), |route| {
                            format!("refused: orchestrator target {} · {refused}", route.name)
                        });
                        vec![said]
                    }
                }
            } else {
                if let Some(input) = self.inputs.get_mut(&q.key) {
                    let _ = input.restore(submit::Draft::Kept(q.raw));
                    self.draft_at(&q.key);
                }
                let why = "writing ended; the line is back in the draft";
                let target = q
                    .redirect
                    .as_ref()
                    .map_or(q.seat.as_str(), |route| route.name.as_str());
                vec![format!("not sent to {target}: {why}")]
            };
            for line in told {
                self.notice(&q.about, line);
            }
            self.reread();
        }
        // A held drag keeps the screen as drawn: re-aging the open asks under it
        // would change the cells it lit.
        if ran || !self.holds_lane() {
            self.show();
        }
        ran
    }

    /// What an ask's outcome shows. A sent ask is the lane's `· sent` header
    /// suffix and only its kept-draft warning is a notice; the lane already
    /// draws an uncertain or undelivered ask in the same words, so those wait
    /// on the hint row until it holds the ask; the rest has no lane line and
    /// is a notice.
    pub(super) fn settle(
        &mut self,
        id: String,
        seat: &str,
        about: &str,
        outcome: submit::Outcome,
    ) -> Vec<String> {
        let check = format!("check {seat} pane (Agents: n/p, oo opens a seat)");
        let word = match outcome {
            submit::Outcome::Sent(_, kept) => {
                self.sent.insert(self.sent_key(about, &id));
                let (at, about) = (Instant::now(), about.to_owned());
                let word = "sent".to_owned();
                self.settling = Some(Settling {
                    at,
                    id,
                    word,
                    about,
                });
                return kept.into_iter().collect();
            }
            submit::Outcome::Unknown(_, said) => {
                return vec![crate::console::input::unrecorded_line(&said, &check)];
            }
            submit::Outcome::Uncertain(_) => format!("uncertain: {check}"),
            submit::Outcome::Held(_) => crate::deliver::HELD_PASTE.to_owned(),
            submit::Outcome::Steered(_) => {
                format!("held, not resent: it may have landed in {seat}'s running turn; {check}")
            }
            submit::Outcome::NotDelivered(_) => "not delivered".to_owned(),
        };
        let (at, about) = (Instant::now(), about.to_owned());
        self.settling = Some(Settling {
            at,
            id,
            word,
            about,
        });
        Vec::new()
    }

    /// `/close`: the session's newest open console ask, or the one named,
    /// through the chat's admission under the same zero-wait locks as a send.
    /// Locks another window holds refuse at once and put the command back.
    pub(super) fn close(&mut self, id: Option<&str>) -> String {
        let Some(writer) = &self.writer else {
            return "refused: not writing".to_owned();
        };
        let waits = id.is_none().then(|| self.recovery.queued()?.close_waits());
        if let Some(refused) = waits.flatten() {
            return refused;
        }
        let entry = id.map_or_else(|| "/close".to_owned(), |id| format!("/close {id}"));
        let (console, lost) = (&writer.console, Cell::default());
        let (lease, lock) = match term::send_locks(console) {
            Ok(locks) => locks,
            Err(why) => {
                let key = writer.key();
                if let Some(input) = self.inputs.get_mut(&key) {
                    input.put_back(entry.as_bytes());
                }
                return format!("refused: {why}");
            }
        };
        let held = LeaseFile { file: lease };
        self.note_holder(&held.file);
        let owns = || self.owns(&lost);
        // A message this app showed paused: its close ends the pause, once.
        let paused = id.map(|id| (console.uuid().to_owned(), id.to_owned()));
        let paused = paused.filter(|paused| self.paused_shown.contains(paused));
        let closed = match &paused {
            Some((_, id)) => console.close_shown(id, owns, lock),
            None => (console.close_owned(id, owns, lock)).map(|closed| closed.line()),
        };
        drop(held);
        self.unproven(lost, entry.as_bytes());
        if let (Ok(_), Some(ended)) = (&closed, &paused) {
            self.end_pause(ended);
        }
        closed.unwrap_or_else(|why| format!("refused: {why}"))
    }
}
