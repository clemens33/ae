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

/// The page offers only the first tap. A proved answer replaces the options.
pub(super) fn on_board(
    dir: &Path,
    board: &Desk,
    item: &Item,
    events: &[Event],
    can_ask: bool,
) -> String {
    if let Some(choices) = crate::choice::parse(&item.text) {
        if let Some(n) = crate::deskcheck::answered::answer(dir, board, item, events) {
            let label = &choices.options[n - 1];
            return format!("{}\nAnswered: {n}) {label}", choices.question);
        }
        if can_ask {
            return options(item.id, &choices, &code(item));
        }
    } else if can_ask {
        return format!("{}{}", item.text, hint(item.id));
    }
    item.text.clone()
}

pub(super) fn route(
    message: &Message,
    sessions: &[RunningSession],
    seat: &Seat,
    origin: &Origin,
) -> Option<Route> {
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
    let reply = |notice| Route::Refused {
        notice,
        text: raw.to_owned(),
    };
    let refuse = |why: String| reply(format!("Nothing was sent. {why}"));
    if message.relayed {
        return Some(refuse(
            "A command that was forwarded or sent through a bot has no effect.".to_owned(),
        ));
    }
    let mut route = routing::default_route(raw, sessions, seat);
    if let Route::Chat { target, text, .. } = &mut route {
        target.seat = target.pair.first().cloned();
        match check(target, id, hash, option, send.is_some(), origin) {
            Ok(offer) if option.is_some() && send.is_none() => return Some(reply(offer)),
            Ok(words) => *text = words,
            Err(why) => return Some(refuse(why)),
        }
    }
    Some(route)
}

// Repeated even for a busy seat: the option may have changed since the last attempt.
fn check(
    target: &Target,
    id: Id,
    hash: &str,
    option: Option<usize>,
    send: bool,
    origin: &Origin,
) -> Result<String, String> {
    let desk = crate::deskstore::read(&target.dir);
    let events = super::desk::journal(&target.dir);
    let words = option.map_or_else(|| format!("{id} explain?"), |k| format!("{id} {k}"));
    // Admission replays a recorded ask and repairs its receipt even after the board changes.
    let request = origin.request_id();
    if (send || option.is_none())
        && events.iter().any(|e| {
            e.reference.as_deref() == Some(request.as_str())
                && crate::deskcheck::is_owner_opening(e, &target.session_id)
        })
    {
        return Ok(words);
    }
    let closed = || format!("{id} is closed.");
    let board = desk
        .map_err(|why| format!("The board cannot be read: {why}."))?
        .ok_or_else(closed)?;
    let item = board.items.iter().find(|i| i.id == id).ok_or_else(closed)?;
    let current = code(item);
    if hash != current {
        let card = card(item, &target.session, &target.pair[0], &current);
        return Err(format!("{id} changed.\n{card}"));
    }
    let Some(k) = option else {
        return Ok(words);
    };
    let labels = crate::choice::parse(&item.text).map_or_else(Vec::new, |c| c.options);
    if let Some(n) = crate::deskcheck::answered::answer(&target.dir, &board, item, &events) {
        return Err(format!("{id} is answered: {n}) {}.", labels[n - 1]));
    }
    let label = labels
        .get(k - 1)
        .ok_or_else(|| format!("{id} has no option {k}."))?;
    if !send {
        return Ok(format!(
            "{id}: {k}) {label}\nSend it: /send_d{}_{k}_{hash}",
            id.number
        ));
    }
    Ok(words)
}
