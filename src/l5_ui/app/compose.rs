//! The chat input: entering the write mode, the lane shown, the route of a typed line, the draft and the guard on quitting.

use super::{
    App, Arm, Armed, Binding, Console, Effect, Entry, Input, Instant, Item, Key, Kind, Lane,
    PathBuf, QUIT_WINDOW, Rc, Reading, Request, SessionEntry, Status, Target, Timestamp, doors,
    guarded_at, model, names, overview, route, term,
};

#[cfg(doc)]
use super::QUIT_GUARD;
use crate::console::input::{Choice, Command, command_to, other_asks};

pub(super) fn labels(body: &str) -> impl Iterator<Item = u8> + '_ {
    use crate::console::card::{Role, layout};
    layout(body).into_iter().filter_map(|part| match part.role {
        Role::Option { label: 1.. } => part.text.bytes().next(),
        _ => None,
    })
}

/// The selection's lane as drawn — its last read with ae's own notices for
/// it merged in by time — and what it was merged from, so a show rebuilds it
/// only when the selection, the read or the notices changed.
pub(super) struct Merged {
    name: String,
    base: Option<Rc<Lane>>,
    notices: u64,
    lane: Rc<Lane>,
}

impl App {
    /// Start or stop writing the selection: the one writer of the entry. A
    /// refused start is HELD. Each is a new entry, and the reader is told
    /// which writer it re-proves.
    pub(super) fn write(&mut self, on: bool) {
        if let Some(input) = self.writer_input_mut() {
            input.cancel_confirmation();
        }
        (self.entered, self.held, self.writer) = (None, None, None);
        self.admitted = None;
        self.entries = self.entries.wrapping_add(1);
        if let Some(name) = self.model.selected().filter(|_| on).map(str::to_owned)
            && let Err(why) = self.enter(&name)
        {
            self.held = Some(why);
        }
        self.publish_writer();
    }

    pub(super) fn publish_writer(&self) {
        if let Some(ask) = &self.ask {
            let binding = self.writer.as_ref().map(|writer| Binding {
                entry: writer.entry,
                console: Console::bound(
                    writer.console.name().to_owned(),
                    writer.console.dir().to_path_buf(),
                    writer.console.uuid().to_owned(),
                ),
                seats: writer.seats.clone(),
            });
            let _ = ask.send(Request::Writing(binding.map(Box::new)));
        }
    }

    /// Enter writing session `name` in this window, bound to the incarnation
    /// and lead pair it proves now — the pair its input was first written
    /// with wins. No writer or admission lock is taken: any number of windows
    /// write one session at once, and only a submit takes the lease. The
    /// entry's instant gates every key after, and an empty composer gets the
    /// kept line back.
    fn enter(&mut self, name: &str) -> Result<(), String> {
        let dir = self.writable(name)?;
        let console = Console::bound(name.to_owned(), dir, self.id(name));
        let pair = console.seats().and_then(term::pair_of)?;
        let key = (name.to_owned(), console.uuid().to_owned());
        let seats = match self.bound.get(&key) {
            Some(bound) => term::still(bound, Ok(pair)).map(|()| bound.clone())?,
            None => pair,
        };
        // Stamped before the recovery work: keys read while it runs still count.
        let at = Instant::now();
        let record = self.recovery.record(console.dir())?;
        self.entered = Some(Entry {
            at,
            named: false,
            pinned: None,
            history: None,
        });
        let input = self.inputs.entry(key.clone()).or_insert_with(|| {
            self.bound.insert(key.clone(), seats.clone());
            let mut input = Input::new(names(&seats));
            let _ = input.tick(Reading::Owner, at);
            input
        });
        let how = "(Agents: n/p, oo opens a seat)";
        let saved = self
            .unsent
            .entry(key)
            .or_insert_with(|| super::unsent::Draft::new(&record));
        let restored = if input.offering() {
            input.reoffer()
        } else if input.draft().is_empty() {
            saved.restore(input, &record, self.recovery.find(&record), how)
        } else {
            Vec::new()
        };
        self.writer = Some(Binding {
            entry: self.entries,
            console,
            seats,
        });
        self.effects(restored);
        self.recount();
        Ok(())
    }

    /// Session `name`'s record directory when it may be written now, else
    /// why not.
    pub(super) fn writable(&self, name: &str) -> Result<PathBuf, String> {
        if !self.fleeted {
            return Err("the fleet is not read yet".to_owned());
        }
        let unrecorded = || format!("{name} has no record directory ae can read");
        let dir = self.dirs.get(name).ok_or_else(unrecorded)?;
        if self.entry(name).map(|entry| entry.status) == Some(Status::Stopped) {
            return Err(format!("{name} is stopped"));
        }
        let unread = "the lead pair is not read yet";
        let pair = self.pairs.get(name).ok_or(unread)?;
        let pair = pair.as_ref().map_err(String::clone)?;
        if let Some(bound) = self.bound.get(&(name.to_owned(), self.id(name))) {
            term::still(bound, Ok(pair.clone()))?;
        }
        Ok(dir.clone())
    }

    /// Session `name`'s recorded `session_id`, empty when not read.
    pub(super) fn id(&self, name: &str) -> String {
        self.ids.get(name).cloned().unwrap_or_default()
    }

    /// Browsing and writing show the same incarnation's draft across entries.
    fn shown_key(&self) -> Option<(String, String)> {
        let name = self.model.selected()?;
        let writer = (self.writer.as_ref())
            .filter(|writer| writer.console.name() == name)
            .map(Binding::key);
        Some(writer.unwrap_or_else(|| (name.to_owned(), self.id(name))))
    }

    pub(super) fn shown_input(&self) -> Option<&Input> {
        self.inputs.get(&self.shown_key()?)
    }

    /// An explicit name wins. A seat kept from an earlier frame takes the
    /// plain body without the prefix or note of a different route.
    pub(super) fn routed(
        &self,
        session: &str,
        raw: &[u8],
        seat: String,
        body: String,
    ) -> (String, String, Option<String>) {
        if raw.starts_with(b"@") {
            return (seat, body, None);
        }
        if let Some(kept) = self.entered.as_ref().and_then(|entry| entry.pinned.clone()) {
            return (kept, body, None);
        }
        let Some(route) = self.route_of(session) else {
            return (seat, body, None);
        };
        let body = match route.prefix {
            Some(prefix) => format!("{prefix}\n{body}"),
            None => body,
        };
        (route.seat, body, route.note)
    }

    /// The route a plain line to `session` takes now, or `None` when the
    /// router names no seat. The one reading both the send and the composer's
    /// address ask, so the address cannot say a seat the line will not reach.
    fn route_of(&self, session: &str) -> Option<route::Route> {
        let entry = self.entry(session);
        let agents = entry.map(|entry| entry.agents.as_slice());
        let takes: Vec<_> = (self.pair.iter())
            .map(|name| {
                let agent = agents.and_then(|agents| agents.iter().find(|a| a.name == *name));
                (name.as_str(), route::take(agent))
            })
            .collect();
        // Each seat's judged quota, matched to the pair by name; a reading of
        // another incarnation of the session weighs nothing.
        let read = (self.pressures.get(session))
            .filter(|(id, _)| *id == self.id(session))
            .map(|(_, seats)| seats.as_slice())
            .unwrap_or_default();
        let quota: Vec<Option<f64>> = (self.pair.iter())
            .map(|name| {
                read.iter()
                    .find(|(seat, _)| seat == name)
                    .and_then(|(_, used)| *used)
            })
            .collect();
        // Use the reader's lane. Our own delivery notes in the painted lane
        // would look like new messages after an answer.
        let shown = self
            .shown
            .get(session)
            .filter(|view| self.ids.get(session) == Some(&view.id));
        let items = shown.map_or(&[][..], |view| view.lane.items.as_slice());
        let current = |seat: &str| {
            let (Some(view), Some(entry)) = (shown, entry) else {
                return false;
            };
            if view.id.is_empty() || entry.session_uuid.as_ref().is_some_and(|id| id != &view.id) {
                return false;
            }
            let agent = entry.agents.iter().find(|agent| agent.name == seat);
            let slot = agent.and_then(|agent| agent.slot.as_deref());
            let roster = view.roster.as_deref().unwrap_or_default();
            roster
                .iter()
                .any(|s| s.name == seat && Some(s.slot.as_str()) == slot)
                && self.pending_allows(session, items, seat)
        };
        let route = route::addressed(&takes, &quota, items, self.world.now.epoch(), current);
        (!route.seat.is_empty()).then_some(route)
    }

    /// The seat the draft would reach and whether the draft named it with
    /// `@`, for the composer's address: `None` for a slash command, a `!`
    /// line, a refused line or a pair the router names no seat in.
    pub(super) fn destination(&self, session: &str) -> Option<(String, bool)> {
        let draft = self.draft.as_bytes();
        match draft.first() {
            Some(b'/' | b'!') => None,
            Some(b'@') => match crate::console::input::command(draft, &self.pair) {
                crate::console::input::Command::Ask { seat, .. } => Some((seat, true)),
                _ => None,
            },
            _ => self.route_of(session).map(|route| (route.seat, false)),
        }
    }

    /// Keep a named address too: the human can erase the name before Enter.
    pub(super) fn painted(&self, to: Option<(String, bool)>) -> Option<((String, String), String)> {
        let home = matches!(self.composer(), super::draw::Composer::Home { .. });
        home.then_some((self.shown_key()?, to?.0))
    }

    /// Check before Input takes the bytes, cursor and images. A busy seat
    /// can wait. A lost frame cannot stand in for the one the key saw.
    fn keep_address(&self, origin: Instant) -> Result<Option<String>, String> {
        let writer = self.writer.as_ref().ok_or("not writing")?;
        let input = self.writer_input().ok_or("no draft for this writer")?;
        let draft = input.draft();
        if input.offering() || draft.is_empty() || draft.starts_with(['@', '/', '!']) {
            return Ok(None);
        }
        if self.frames.gone(origin) {
            return Err("the address frame expired - press Enter again".to_owned());
        }
        let Some((key, seat)) = &self.layout_at(origin).addressed else {
            return Ok(None);
        };
        let name = writer.console.name();
        self.writable(name)?;
        if *key != writer.key()
            || self.model.selected() != Some(name)
            || self.ids.get(name).map(String::as_str) != Some(writer.console.uuid())
        {
            return Err("the writer changed - check the address".to_owned());
        }
        if !self.pair.contains(seat) {
            return Err(format!("{seat} left the pair"));
        }
        if self.route_of(name).is_some_and(|route| route.seat == *seat) {
            return Ok(None);
        }
        let agent = self
            .entry(name)
            .and_then(|e| e.agents.iter().find(|a| a.name == *seat))
            .ok_or_else(|| format!("{seat} is missing"))?;
        if let route::Take::No(why) = route::take(Some(agent)) {
            return Err(format!("{seat} {why}"));
        }
        Ok(Some(seat.clone()))
    }

    /// Whether this window writes: it entered, holding no lock for it.
    pub(super) fn composing(&self) -> bool {
        self.entered.is_some()
    }

    /// Show the selected session from what was answered: its last read lane,
    /// or `loading` until its first read lands — never another session's
    /// lane — and its open asks and working dir from the fleet's read.
    pub(super) fn show(&mut self) {
        let (now, user) = (Timestamp::now(), doors::home());
        let Some(name) = self.model.selected().map(str::to_owned) else {
            (self.lane, self.overview) = (Rc::default(), overview::Overview::default());
            self.loading = false;
            return;
        };
        // An inert panel shows no lane and writes nothing: its one line says why.
        if let Some(line) = self.panel_line().filter(|_| self.orch.active) {
            (self.lane, self.overview) = (Rc::default(), overview::Overview::default());
            (self.merged, self.loading, self.pair) = (None, false, Vec::new());
            self.read_only.clone_from(&line);
            self.read_line = line;
            return;
        }
        self.read_only = self.writable(&name).err().unwrap_or_default();
        let stopped = format!("{name} is stopped");
        self.read_line = if self.read_only == stopped {
            format!("{stopped}; s starts it")
        } else {
            self.read_only.clone()
        };
        if self.held.is_some() && !self.read_only.is_empty() && !self.orch.active {
            self.held = Some(self.read_only.clone());
        }
        let pair = self.pairs.get(&name).and_then(|pair| pair.as_deref().ok());
        self.pair = pair.map(names).unwrap_or_default();
        if !self.fleeted {
            (self.lane, self.overview) = (Rc::default(), overview::Overview::default());
            self.loading = true;
            return;
        }
        let empty = SessionEntry::new(&name, Status::Unknown);
        let entry = self.entry(&name).unwrap_or(&empty).clone();
        if !self.dirs.contains_key(&name) {
            let gap = format!("{name} has no record directory ae can read");
            let lane = Rc::new(Lane {
                items: Vec::new(),
                coverage: vec![gap.clone()],
            });
            self.lane = self.merge(&name, Some(lane));
            self.loading = false;
            self.overview = overview::of(&entry, None, user.as_deref(), now);
            return;
        }
        // The bound panel draws only its own incarnation's read: a lane
        // another uuid answered under the seat's name stays `loading`.
        let pin = (self.orch.panel.as_ref())
            .and_then(super::panel::Panel::pin)
            .filter(|_| self.orch.active);
        let shown = (self.shown.get(&name))
            .filter(|shown| pin.is_none_or(|pin| shown.id == pin))
            .map(|shown| (shown.id.clone(), Rc::clone(&shown.lane)));
        self.loading = shown.is_none();
        let (id, read) = shown.unzip();
        self.lane = self.merge(&name, read);
        self.remember_paused(id.as_deref());
        self.overview = overview::of(&entry, self.needs.get(&name), user.as_deref(), now);
    }

    /// Remember each message the shown lane, read as session incarnation
    /// `session`, stands paused: the first `/close` of one ends that pause.
    fn remember_paused(&mut self, session: Option<&str>) {
        let Some(session) = session else {
            return;
        };
        for item in &self.lane.items {
            if let Kind::Paused { id } = &item.kind {
                self.paused_shown.insert((session.to_owned(), id.clone()));
            }
        }
    }

    /// The pause `ended` is over: forget it, and take its row out of the read
    /// that showed it, so no redraw of that read brings either back.
    pub(super) fn end_pause(&mut self, ended: &(String, String)) {
        self.paused_shown.remove(ended);
        let (session, id) = ended;
        let row = |item: &Item| matches!(&item.kind, Kind::Paused { id: of } if of == id);
        for shown in self.shown.values_mut() {
            if shown.id == *session && shown.lane.items.iter().any(row) {
                let lane = Rc::make_mut(&mut shown.lane);
                lane.items.retain(|item| !row(item));
            }
        }
    }

    /// Session `name`'s lane `base` with ae's own notices in it by time —
    /// its own, and those of a session no longer recorded — built once per
    /// read and per notice rather than on every show.
    pub(super) fn merge(&mut self, name: &str, base: Option<Rc<Lane>>) -> Rc<Lane> {
        let same = |merged: &&Merged| {
            merged.notices == self.noticed
                && merged.name == name
                && merged.base.as_ref().map(Rc::as_ptr) == base.as_ref().map(Rc::as_ptr)
        };
        if let Some(merged) = self.merged.as_ref().filter(same) {
            return Rc::clone(&merged.lane);
        }
        let dirs = &self.dirs;
        let mut notices = (self.notices.iter())
            .filter(|(of, _)| of == name || !dirs.contains_key(of))
            .map(|(_, item)| item.clone())
            .peekable();
        // A waiting row shows in the lane of the session that sent it, or in
        // the selected one when that session is no longer recorded.
        let sessions = &self.row_sessions;
        let rows: Vec<_> = (self.rows.iter())
            .filter(|row| {
                sessions
                    .get(&row.id)
                    .is_none_or(|of| of == name || !dirs.contains_key(of))
            })
            .collect();
        if notices.peek().is_none() && rows.is_empty() {
            return base.unwrap_or_default();
        }
        let mut lane = base.as_deref().cloned().unwrap_or_default();
        // A paused message stands last too, in one row: the queue's own, while
        // this app still has the message.
        let (mut paused, read): (Vec<Item>, Vec<Item>) = std::mem::take(&mut lane.items)
            .into_iter()
            .partition(|item| matches!(item.kind, Kind::Paused { .. }));
        paused.retain(|item| match &item.kind {
            Kind::Paused { id } => self.rows.iter().all(|row| row.id != *id),
            _ => true,
        });
        lane.items = read;
        lane.items.extend(notices);
        lane.items.sort_by_key(|item| item.micros);
        lane.items.extend(paused);
        // The waiting rows stay last, below everything read.
        let micros = Timestamp::now().epoch().saturating_mul(1_000_000);
        lane.items.extend(rows.into_iter().map(|row| Item {
            micros,
            kind: Kind::Said {
                who: "ae".to_owned(),
            },
            body: format!("@{}: {}", row.seat, row.words),
            record: None,
        }));
        let lane = Rc::new(lane);
        self.merged = Some(Merged {
            name: name.to_owned(),
            base,
            notices: self.noticed,
            lane: Rc::clone(&lane),
        });
        lane
    }

    pub(super) fn entry(&self, name: &str) -> Option<&SessionEntry> {
        self.world.sessions.iter().find(|entry| entry.name == name)
    }

    /// Whether Enter may start a line: the selection's last reading proved
    /// it, and no seat's screen stands in the chat's place.
    pub(super) fn can_compose(&self) -> bool {
        self.read_only.is_empty()
            && self.model.selected().is_some()
            && !self.model.peek_open()
            && !self.model.reader_open()
    }

    pub(super) fn target(&self, name: &str) -> Target {
        let panel = self.orch.active && name == super::ORCH && self.panel_line().is_none();
        Target::of(name, panel || self.orch.holder.as_deref() == Some(name))
    }

    pub(super) fn writer_input(&self) -> Option<&Input> {
        self.inputs.get(&self.writer.as_ref()?.key())
    }

    pub(super) fn writer_input_mut(&mut self) -> Option<&mut Input> {
        self.inputs.get_mut(&self.writer.as_ref()?.key())
    }

    pub(super) fn warning_unpainted(&self) -> bool {
        self.writer_input().is_some_and(Input::warning_unpainted)
    }

    /// Recall only whole human asks. A collapsed attachment has lost its path.
    /// Always quote a command with a seat so replay can only ask.
    fn history(&self) -> Vec<String> {
        let Some(writer) = &self.writer else {
            return Vec::new();
        };
        let pair = names(&writer.seats);
        self.lane
            .items
            .iter()
            .rev()
            .filter_map(|item| {
                let Kind::Asked {
                    to,
                    gap: None,
                    via: None,
                    ..
                } = &item.kind
                else {
                    return None;
                };
                let body = item.body.as_str();
                if body.contains("[Image #") || body.contains("[File: ") {
                    return None;
                }
                let routed = body.split_once('\n').filter(|(head, _)| {
                    head.starts_with("(routed to you: ") && head.ends_with(')')
                });
                let words = routed.map_or(body, |(_, words)| words);
                if words.starts_with(['@', '!', '/'])
                    || (routed.is_none() && pair.iter().skip(1).any(|seat| seat == to))
                {
                    Some(format!("@{to} {words}"))
                } else {
                    Some(words.to_owned())
                }
            })
            .take(20)
            .collect()
    }

    /// A recalled line stays ordinary input, with no pending delivery.
    fn recall(&mut self, key: &Key) -> bool {
        if !matches!(key, Key::Up | Key::Down) {
            if let Some(entry) = &mut self.entered {
                entry.history = None;
            }
            return false;
        }
        let starting = self
            .entered
            .as_ref()
            .is_some_and(|entry| entry.history.is_none());
        if starting {
            if *key != Key::Up || !self.writer_input().is_some_and(Input::composer_free) {
                return false;
            }
            let history = self.history();
            if let Some(entry) = &mut self.entered {
                entry.history = Some((history, 0));
            }
        }
        let current = self.writer_input().map(Input::unsent).unwrap_or_default();
        let Some((lines, index)) = self
            .entered
            .as_mut()
            .and_then(|entry| entry.history.as_mut())
        else {
            return false;
        };
        let expected = index
            .checked_sub(1)
            .and_then(|at| lines.get(at))
            .map_or("", String::as_str);
        if current != expected.as_bytes() {
            if let Some(entry) = &mut self.entered {
                entry.history = None;
            }
            return false;
        }
        *index = if *key == Key::Up {
            (*index + 1).min(lines.len())
        } else {
            index.saturating_sub(1)
        };
        let text = index
            .checked_sub(1)
            .and_then(|at| lines.get(at))
            .cloned()
            .unwrap_or_default();
        self.clear_composer_selection();
        if let Some(input) = self.writer_input_mut() {
            input.recall(&text);
        }
        true
    }

    fn sight(&self, origin: Instant) -> Option<(String, Vec<u64>)> {
        let frame = self.layout_at(origin);
        let (home, seat) = frame.addressed.as_ref()?;
        let back = frame.scroll?.back;
        let lane = frame.lane_area()?;
        let covered = if self.orch.active {
            let outer = &self.orch.panel.as_ref()?.column;
            let main = outer.frames.at(&outer.layout, origin);
            outer.frames.gone(origin)
                || main.panel != frame.panel
                || main.settings_page_rows > 0
                || main.shows_modal()
        } else {
            frame.panel.is_some_and(|p| lane.intersects(p))
        };
        let stale = self.frames.gone(origin) || *home != self.writer.as_ref()?.key();
        if stale || covered || frame.shows_modal() {
            return None;
        }
        let mut whole = Vec::new();
        for &(key, offset, rows) in &frame.turns {
            let fits = back <= offset && offset + rows <= back + frame.page_rows;
            if fits && !frame.folds.iter().any(|&(turn, _)| turn == key) {
                whole.push(key);
            }
        }
        Some((seat.clone(), whole))
    }

    fn choice(&self, key: &Key) -> Option<Choice> {
        if !matches!(key, Key::Enter | Key::Redirect) {
            return None;
        }
        let input = self.writer_input()?;
        let writer = self.writer.as_ref()?;
        let (name, id) = writer.key();
        let raw = input.unsent();
        let parsed = command_to(&raw, &names(&writer.seats), input.speaker());
        let Command::Ask { seat, body } = parsed else {
            return None;
        };
        let answer = body.trim();
        let seat = self.routed(&name, &raw, seat, String::new()).0;
        let view = self.shown.get(&name);
        let lane = view.filter(|v| v.id == id && !id.is_empty());
        let items = || lane.into_iter().flat_map(|v| &v.lane.items);
        let asking = items().filter_map(|i| match &i.kind {
            Kind::Card { seat } => Some(seat.clone()),
            _ => None,
        });
        let other = other_asks(&asking.collect::<Vec<_>>(), &seat, answer)
            .filter(|_| !raw.starts_with(b"@"));
        let known = input.sight().is_some() && !id.is_empty();
        let offered = |ch| self.offered.get(&id).is_some_and(|set| set.contains(ch));
        let letter = match answer.as_bytes() {
            [b] if b.is_ascii_alphabetic() && (!known || offered(b)) => Some(*b),
            [_, ..] if other.is_some() || answer.bytes().all(|b| b.is_ascii_digit()) => None,
            _ => return None,
        };
        let current = |i: &&Item| matches!(&i.kind, Kind::Card { seat: of } if of == &seat);
        let card = items().find(current);
        let safe = input.sight().zip(card).is_some_and(|((to, keys), item)| {
            (raw.starts_with(b"@") || *to == seat)
                && keys.contains(&super::lane_key(item))
                && letter.is_none_or(|ch| labels(&item.body).any(|b| b == ch))
        });
        let warning = if !safe || input.confirming() {
            let asks = card.map_or_else(|| "nothing now".into(), |i| format!("now: {}", i.body));
            Some(format!(
                "{seat} asks {asks}. Enter sends {answer} to {seat}, Esc keeps the text"
            ))
        } else {
            other
        };
        let facts = (raw, seat, card.map(super::lane_key));
        Some(Choice { facts, warning })
    }

    fn compose_effects(&mut self, key: Key, origin: Instant) -> Vec<Effect> {
        if self.recall(&key) {
            self.draft_changed();
            return Vec::new();
        }
        let Some(writer) = &self.writer else {
            return Vec::new();
        };
        let choice = self.choice(&key);
        let target = (key != Key::CopyDraft).then(|| self.target(writer.console.name()));
        let fleet = (key == Key::Enter).then(|| {
            let running = self
                .world
                .sessions
                .iter()
                .filter(|entry| entry.status == Status::Running)
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>();
            let route = self
                .orch
                .route
                .as_ref()
                .filter(|route| {
                    self.entry(&route.name)
                        .is_some_and(|entry| entry.status == Status::Running)
                        && self.ids.get(&route.name) == Some(&route.uuid)
                })
                .cloned();
            (running, route)
        });
        let Some(input) = self.writer_input_mut() else {
            return Vec::new();
        };
        if let Some(target) = target {
            input.set_target(target);
        }
        if let Some((running, route)) = fleet {
            input.set_running(Some(running));
            input.set_route(route);
        }
        let edits = key.edits_draft() || matches!(key, Key::Enter | Key::Redirect);
        let effects = input.keyed_with_clipboard(vec![(key, origin)], false, choice);
        if edits {
            self.draft_changed();
        }
        if let [Effect::Ask { raw, .. } | Effect::Redirect { raw, .. }] = effects.as_slice()
            && let Some(writer) = &self.writer
            && self
                .unsent
                .get(&writer.key())
                .is_some_and(|draft| draft.written)
            && let Some(input) = self.writer_input_mut()
        {
            // The old copy is still on disk. A send now could offer it twice.
            let carried = input.take_entered();
            let _ = input.take_redirect();
            input.give_back(raw, carried);
            self.draft_changed();
            // The checkpoint also refuses a changed session. Give the
            // writer the same reason and held state as Send would.
            if let Some(writer) = &self.writer
                && let Err(why) = term::still(&writer.seats, writer.console.seats())
            {
                self.flash = None;
                self.take(Reading::NotOwner(why.clone()), origin);
                return vec![Effect::Print(format!("refused: {why}"))];
            }
            return vec![Effect::Print(
                "refused: could not remove the saved text".to_owned(),
            )];
        }
        effects
    }

    /// One key while composing: Esc keeps the draft and browses, ^C over an
    /// empty composer quits (over text it clears, see [`App::clear_draft`]),
    /// one read before the entry began is dropped, and anything else is
    /// the chat's own input. `None` quits.
    pub(super) fn compose(&mut self, key: Key, origin: Instant) -> Option<()> {
        let made = origin;
        // The browse paste that started this entry keeps every fragment.
        let origin = match (&key, &self.entered) {
            (Key::Pasted(_), Some(entry)) if self.admitted == Some(origin) => entry.at,
            _ => origin,
        };
        match key {
            Key::Escape if !self.writer_input().is_some_and(Input::takes_escape) => {
                self.write(false);
            }
            Key::Interrupt if self.clear_draft(origin) => {}
            Key::Interrupt => return None,
            _ if self.entered.as_ref().is_some_and(|entry| origin < entry.at) => {
                if let Some(entry) = self.entered.as_mut().filter(|entry| !entry.named) {
                    entry.named = true;
                    let line = "dropped the keys typed before writing started";
                    self.effects(vec![Effect::Print(line.to_owned())]);
                }
            }
            Key::PageUp | Key::PageDown => {
                let page = if key == Key::PageUp {
                    model::Key::PageUp
                } else {
                    model::Key::PageDown
                };
                let _ = self.model.key(page, &self.fleet, false);
            }
            key => {
                // Refuse before pinning the painted address or clearing the
                // selection. The next Enter checks its own frame.
                if let Some((token, _)) = &self.clipboard
                    && let Some(writer) = &self.writer
                    && token == &(writer.key(), writer.entry)
                    && let Some(warning) = key.during_image_read()
                {
                    let _ = self.model.newest();
                    self.effects(vec![warning]);
                    return Some(());
                }
                if key == Key::Enter {
                    match (self.keep_address(origin), &mut self.entered) {
                        (Ok(seat), Some(entry)) => entry.pinned = seat,
                        (Ok(_), None) => return Some(()),
                        (Err(why), _) => {
                            let _ = self.model.newest();
                            self.effects(vec![Effect::Print(format!("refused: {why}"))]);
                            return Some(());
                        }
                    }
                }
                if key.edits_draft() || matches!(key, Key::Enter | Key::Redirect) {
                    self.clear_composer_selection();
                }
                let had_text = self.protects();
                let deleting = matches!(
                    key,
                    Key::ClearLine | Key::KillBigWord | Key::KillWord | Key::KillToEnd
                );
                if !had_text && matches!(key, Key::Text(_) | Key::Pasted(_) | Key::Newline) {
                    let sight = self.sight(made);
                    if let Some(input) = self.writer_input_mut() {
                        input.remember(sight);
                    }
                }
                let effects = self.compose_effects(key, origin);
                if deleting && had_text && !self.protects() {
                    self.cleared_note(origin);
                }
                if !effects.is_empty() {
                    let reread = !matches!(effects.as_slice(), [Effect::Copy(_)]);
                    if reread && self.warning_unpainted() {
                        let _ = self.model.newest();
                    }
                    self.effects(effects);
                    if reread {
                        self.reread();
                    }
                }
                let wanted = self
                    .writer_input_mut()
                    .map(|input| std::mem::take(&mut input.kept_wanted));
                if wanted == Some(true)
                    && let Some(key) = self.writer.as_ref().map(Binding::key)
                {
                    self.offer_next(&key);
                }
                if !self.writer_input().is_some_and(Input::confirming)
                    && let Some(entry) = &mut self.entered
                {
                    entry.pinned = None;
                }
            }
        }
        Some(())
    }

    /// One key while HELD: Esc browses, ^C quits, Enter tries the entry
    /// again, and anything else is swallowed. `None` quits.
    pub(super) fn retry(&mut self, key: &Key) -> Option<bool> {
        match key {
            Key::Interrupt => return None,
            Key::Escape => self.write(false),
            Key::Enter => self.write(true),
            Key::Pasted(_) => self.refuse_paste("not writing - Esc browses first"),
            _ => return Some(false),
        }
        Some(true)
    }

    /// ^C over text in the composer on show — the writer's draft, or the one
    /// Esc kept — clears it whole and keeps it for `^Y`; the app never quits
    /// over text. Whether it cleared.
    pub(super) fn clear_draft(&mut self, origin: Instant) -> bool {
        let Some(name) = self.model.selected().map(str::to_owned) else {
            return false;
        };
        let writer = self.writer.as_ref().map(Binding::key);
        let key = writer.unwrap_or_else(|| (name.clone(), self.id(&name)));
        let cleared = self.inputs.get_mut(&key).is_some_and(Input::clear);
        if cleared {
            self.draft_at(&key);
            self.clear_composer_selection();
            self.cleared_note(origin);
        }
        cleared
    }

    /// ^C over an empty composer within [`QUIT_GUARD`] of a clear arms a quit
    /// instead of making it, so a ^C meant for the text never ends the app.
    /// Whether it only armed.
    pub(super) fn guard_quit(&mut self, origin: Instant) -> bool {
        if !self.guarded(origin) {
            return false;
        }
        let armed = self.press(Arm::Interrupt, origin).is_none();
        self.cleared_at = self.cleared_at.filter(|_| armed);
        armed
    }

    /// Whether a ^C pressed at `origin` falls inside [`QUIT_GUARD`] of the last
    /// clear: the press's own time, never the clock when it is looked at.
    fn guarded(&self, origin: Instant) -> bool {
        guarded_at(self.cleared_at, origin)
    }

    /// The hint row's word after a clear: how the text comes back.
    fn cleared_note(&mut self, origin: Instant) {
        self.cleared_at = Some(origin);
        let how = if self.composing() {
            "^Y"
        } else {
            "Enter, then ^Y"
        };
        let line = format!("draft cleared · {how} brings it back");
        self.flash = Some((line, Instant::now()));
    }

    /// Whether the composer on show holds text a ^C would clear.
    pub(super) fn has_text(&self) -> bool {
        self.shown_input()
            .is_some_and(|input| !input.draft().is_empty())
    }

    /// Whether a ^C here would lose a draft only this process holds.
    pub(super) fn protects(&self) -> bool {
        let input = self.writer.as_ref().map(Binding::key);
        let input = input.and_then(|key| self.inputs.get(&key));
        input.is_some_and(|input| !input.draft().is_empty())
    }

    /// Press `what`: the arm it completes (the same kind, left within the
    /// window by the key before), else it arms and nothing completes.
    pub(super) fn press(&mut self, what: Arm, origin: Instant) -> Option<Arm> {
        let kind = std::mem::discriminant(&what);
        let held = |armed: &Armed| {
            std::mem::discriminant(&armed.what) == kind
                && origin.saturating_duration_since(armed.at) <= QUIT_WINDOW
        };
        let completed = self.armed.take().filter(held);
        if completed.is_none() {
            self.armed = Some(Armed { at: origin, what });
        }
        completed.map(|armed| armed.what)
    }

    /// A paste the app did not take: the hint row says why.
    pub(super) fn refuse_paste(&mut self, why: &str) {
        self.flash = Some((format!("paste not taken: {why}"), Instant::now()));
    }
}
