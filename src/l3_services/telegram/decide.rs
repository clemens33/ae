//! Plain Telegram commands bind a choice to the current board line.
use std::fmt::Write as _;
use std::path::Path;

use super::inbound::{Message, Origin};
use super::routing::{self, Route, RunningSession, Seat, Target};
use crate::choice::Choices;
use crate::desk::{self, Desk, Id, Item};
use crate::events::Event;

pub(super) fn code(item: &Item) -> String {
    crate::install::sha256_hex(desk::record_line(item).as_bytes())[..10].to_owned()
}

fn options(id: Id, choices: &Choices, hash: &str) -> String {
    let mut out = choices.question.clone();
    for (index, label) in choices.options.iter().enumerate() {
        let k = index + 1;
        let mark = if choices.recommend == Some(k) {
            " (recommended)"
        } else {
            ""
        };
        let _ = write!(out, "\n{k}) {label}{mark} /d{}_{k}_{hash}", id.number);
    }
    out
}

fn hint(id: Id) -> String {
    format!("\nType {id} <answer>.")
}

pub(super) fn card(item: &Item, session: &str, lead: &str, hash: &str) -> String {
    let id = item.id;
    let mut out = format!("[{session}] {lead} Decision {id}\n");
    let parsed = crate::choice::parse(&item.text);
    if let Some(choices) = &parsed {
        out.push_str(&options(id, choices, hash));
    } else {
        out.push_str(&item.text);
    }
    for link in &item.links {
        out.push('\n');
        out.push_str(if link.starts_with('/') { "file" } else { link });
    }
    if parsed.is_none() {
        out.push_str(&hint(id));
    }
    format!("{out}\nExplain: /d{}_explain_{hash}", id.number)
}

/// The page offers the numbered commands. A proved answer replaces the options; an open
/// question says how long it waits at `now`.
pub(super) fn on_board(
    dir: &Path,
    board: &Desk,
    item: &Item,
    events: &[Event],
    can_ask: bool,
    now: i64,
) -> String {
    let waits = crate::deskcheck::answered::waits_since(board, events, item.id)
        .and_then(|since| crate::time::waits(now.saturating_sub(since.epoch())));
    let aged = |text: &str| match &waits {
        Some(words) => format!("{text} · {words}"),
        None => text.to_owned(),
    };
    if let Some(mut choices) = crate::choice::parse(&item.text) {
        if let Some(n) = crate::deskcheck::answered::answer(dir, board, item, events) {
            let label = &choices.options[n - 1];
            return format!("{}\nAnswered: {n}) {label}", choices.question);
        }
        if can_ask {
            choices.question = aged(&choices.question);
            return options(item.id, &choices, &code(item));
        }
    } else if can_ask {
        return format!("{}{}", aged(&item.text), hint(item.id));
    }
    aged(&item.text)
}

/// Only the bounded id, action and fixed reason may reach the pane. The label is for the phone.
pub(super) struct Tap {
    pub route: Route,
    pub detail: String,
    pub receipt: Option<String>,
}

pub(super) fn route(
    message: &Message,
    sessions: &[RunningSession],
    seat: &Seat,
    origin: &Origin,
) -> Option<Tap> {
    let raw = message.text.trim();
    let command = routing::unaddressed(raw.strip_prefix('/')?)?;
    let send = command.strip_prefix("send_");
    let (number, tail) = send.unwrap_or(command).strip_prefix('d')?.split_once('_')?;
    let id = desk::parse_id(&format!("D{number}"))?;
    let (action, hash) = tail.split_once('_')?;
    if hash.len() != 10 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let option = match action.as_bytes() {
        b"explain" if send.is_none() => None,
        [digit @ b'1'..=b'9'] => Some(usize::from(*digit - b'0')),
        _ => return None,
    };
    let detail = |reason: &str| format!("{reason} {id} {action}");
    let refuse = |(reason, why): (&'static str, String)| Tap {
        route: Route::Refused {
            notice: format!("Nothing was sent. {why}"),
            text: raw.to_owned(),
        },
        detail: detail(reason),
        receipt: None,
    };
    if message.relayed {
        return Some(refuse((
            "forwarded",
            "A command that was forwarded or sent through a bot has no effect.".to_owned(),
        )));
    }
    let mut route = routing::default_route(raw, sessions, seat);
    let mut receipt = None;
    let mut reason = "unavailable";
    if let Route::Chat { target, text, .. } = &mut route {
        target.seat = target.pair.first().cloned();
        let label = match check(target, id, hash, option, origin) {
            Ok(label) => label,
            Err(why) => return Some(refuse(why)),
        };
        if let Some(k) = option {
            *text = format!("{id} {k}");
            let change = format!("Type {id} <other number> to change it.");
            receipt = Some(format!("{id}: {k}) {label}. {change}"));
        } else {
            *text = format!("{id} explain?");
        }
        reason = "delivery";
    }
    Some(Tap {
        route,
        detail: detail(reason),
        receipt,
    })
}

// Repeated even for a busy seat: the option may have changed since the last attempt.
fn check(
    target: &Target,
    id: Id,
    hash: &str,
    option: Option<usize>,
    origin: &Origin,
) -> Result<String, (&'static str, String)> {
    let closed = || ("closed", format!("{id} is closed."));
    let board = crate::deskstore::read(&target.dir)
        .map_err(|why| ("unreadable", format!("The board cannot be read: {why}.")))
        .and_then(|b| b.ok_or_else(closed));
    let events = super::desk::journal(&target.dir);
    // Admission replays a recorded ask and repairs its receipt even after the board changes.
    let request = origin.request_id();
    if events.iter().any(|e| {
        e.reference.as_deref() == Some(request.as_str())
            && crate::deskcheck::is_owner_opening(e, &target.session_id)
    }) {
        // Never attach a successor's label to a recorded ask.
        return Ok(board
            .ok()
            .and_then(|b| b.items.into_iter().find(|i| i.id == id && code(i) == hash))
            .and_then(|i| crate::choice::parse(&i.text))
            .and_then(|c| c.options.get(option? - 1).cloned())
            .unwrap_or_else(|| "(original label unavailable)".to_owned()));
    }
    let board = board?;
    let item = board.items.iter().find(|i| i.id == id).ok_or_else(closed)?;
    let current = code(item);
    if hash != current {
        let card = card(item, &target.session, &target.pair[0], &current);
        return Err(("changed", format!("{id} changed.\n{card}")));
    }
    let Some(k) = option else {
        return Ok(String::new());
    };
    let labels = crate::choice::parse(&item.text).map_or_else(Vec::new, |c| c.options);
    if let Some(n) = crate::deskcheck::answered::answer(&target.dir, &board, item, &events) {
        let why = crate::deskcheck::answered::answered_words(id, n, &labels[n - 1]);
        return Err(("answered", why));
    }
    labels
        .get(k - 1)
        .cloned()
        .ok_or_else(|| ("invalid", format!("{id} has no option {k}.")))
}
