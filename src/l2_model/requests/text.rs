//! Read the delivered text of the records selected by the request table.

use std::io::{self, Write};
use std::path::Path;

use super::{
    Event, RoutingMember, SessionKey, Status, body_nonce, displayed, extract, history, strict,
};
use crate::store::{self, SourceRead};

const CAP: u64 = 65_536;

type Homes = fn(&Path, &str) -> io::Result<Vec<String>>;

/// Resolve a pinned participant by its stable id, as reply does. A session
/// that took over the old name after a rename has no part in this request.
fn peer(
    dir: &Path,
    name: &RoutingMember,
    pin: &RoutingMember,
    homes: Homes,
) -> Option<std::path::PathBuf> {
    let recorded = name.value()?;
    let old = crate::tracked::participant_dir(dir, recorded).ok()?;
    if !pin.is_present() {
        return Some(old);
    }
    let id = pin.value().filter(|id| crate::events::is_session_id(id))?;
    let names = homes(crate::inventory::Roots::home_of(dir)?, id).ok()?;
    let [current] = names.as_slice() else {
        return None;
    };
    crate::tracked::participant_dir(dir, current).ok()
}

/// The record must decode with the same id and action as the compatibility
/// reader saw. Never take a body path from a damaged line.
fn record(line: &[u8], id: &str) -> Option<Event> {
    let event = strict(line).1?;
    (event.reference.as_deref() == Some(id) && event.action.as_bytes() == extract(line, "action"))
        .then_some(event)
}

/// Read only the leaf under a participant's own messages directory. A rename
/// can leave the journal's absolute path stale. The reply helper can also have
/// stored a reply on the asker's side of a mirrored request.
fn stored(dir: &Path, event: &Event, homes: Homes) -> Option<Result<String, String>> {
    let recorded = Path::new(event.body_file.as_deref()?);
    let name = recorded.file_name()?.to_str()?;
    let id = event.reference.as_deref()?;
    body_nonce(id, &event.action, name)?;
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return None;
    }
    let peers = [
        (&event.actor_session, &event.actor_session_id),
        (&event.target_session, &event.target_session_id),
    ]
    .into_iter()
    .filter_map(|(name, pin)| peer(dir, name, pin, homes))
    .filter(|peer| peer != dir);
    for session in std::iter::once(dir.to_owned()).chain(peers) {
        if store::prove_real_directory(&session).is_err() {
            continue;
        }
        let messages = session.join("messages");
        match store::classify_directory(&messages) {
            Ok(()) => {}
            Err(SourceRead::Absent) => continue,
            Err(_) => return None,
        }
        let file = messages.join(name);
        match store::read_nofollow_capped(&file, CAP) {
            Ok(SourceRead::Absent) => {}
            Ok(SourceRead::Ready(bytes)) => {
                return String::from_utf8(bytes)
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(Ok);
            }
            Err(store::Oversized) => {
                let safe = file.to_str().filter(|s| !s.chars().any(char::is_control))?;
                let path = crate::words::shell_word(safe);
                return Some(Err(format!(
                    "[the text has more than {CAP} bytes: cat {path}]"
                )));
            }
            Ok(SourceRead::Invalid(_) | SourceRead::Unreadable(_)) => return None,
        }
    }
    None
}

fn heading(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|ch| !ch.is_control())
        .collect()
}

fn indent(out: &mut impl Write, text: &str) -> io::Result<()> {
    for line in text.split_terminator('\n') {
        let safe: String = line
            .chars()
            .filter(|&ch| ch == '\t' || !ch.is_control())
            .collect();
        writeln!(out, "    {safe}")?;
    }
    Ok(())
}

struct Part {
    actor: String,
    summary: String,
    names_file: bool,
    body: Option<Result<String, String>>,
}

impl Part {
    fn read(dir: &Path, line: &[u8], id: &str, homes: Homes) -> Self {
        if let Some(event) = record(line, id) {
            return Self::from_event(dir, &event, homes);
        }
        // The table can still read words from a damaged record. Its file
        // name is evidence of missing text, never permission to open a file.
        let word = |key| String::from_utf8_lossy(&extract(line, key)).into_owned();
        Self {
            actor: word("actor"),
            summary: word("summary"),
            names_file: !extract(line, "body_file").is_empty(),
            body: None,
        }
    }

    fn from_event(dir: &Path, event: &Event, homes: Homes) -> Self {
        let body = if crate::events::opens_request(&event.action) || event.action == "reply" {
            stored(dir, event, homes)
        } else {
            None
        };
        Self {
            actor: event.actor.clone(),
            summary: event.summary.clone().unwrap_or_default(),
            names_file: event.body_file.as_deref().is_some_and(|s| !s.is_empty()),
            body,
        }
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        if let Some(Ok(text)) = &self.body {
            return indent(out, text);
        }
        indent(out, &self.summary)?;
        if let Some(Err(note)) = &self.body {
            indent(out, note)?;
        } else if self.names_file || self.summary.chars().count() >= crate::state::REASON_MAX {
            writeln!(
                out,
                "    [the stored text is missing, empty or unreadable; the journal keeps at most 600 characters]"
            )?;
        }
        Ok(())
    }
}

/// Read a single row from the session's full history, without seat filtering.
pub(crate) fn show(
    dir: &Path,
    id: &str,
    out: &mut impl Write,
    err: &mut impl Write,
    homes: Homes,
) -> io::Result<u8> {
    if store::prove_real_directory(dir).is_err() {
        writeln!(
            err,
            "ae: cannot read request {} in this session",
            heading(id.as_bytes())
        )?;
        return Ok(crate::state::EXIT_FAILED);
    }
    let container = store::open(dir).complete_records();
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let own_id = crate::meta::session_id_in(dir);
    let key = SessionKey::new(name, &own_id);
    let mut opening = None;
    let mut closing = None;
    let mut damage = crate::damage::Damage::default();
    let (rows, _) = history(
        &container,
        key,
        None,
        &mut damage,
        |reference, first, last, end| {
            if reference == id.as_bytes() {
                opening = Some(Part::read(dir, first, id, homes));
                closing = last
                    .map(|line| Part::read(dir, line, id, homes))
                    .or_else(|| {
                        end.filter(|event| {
                            event.action == crate::events::RETIRE_REQUEST && event.summary.is_some()
                        })
                        .map(|event| Part::from_event(dir, event, homes))
                    });
            }
        },
    );
    let Some(row) = rows.iter().find(|row| row.id == id.as_bytes()) else {
        if let Some(warning) = damage.warning(&store::open(dir).events_path(), false) {
            writeln!(err, "{warning}")?;
        }
        writeln!(err, "ae: unknown request {}", heading(id.as_bytes()))?;
        return Ok(crate::state::EXIT_FAILED);
    };
    writeln!(
        out,
        "request {}: {} from {} to {}, {}",
        heading(&row.id),
        heading(&row.kind),
        heading(&row.sender_cell()),
        heading(displayed(&row.to)),
        row.status_cell()
    )?;
    if let Some(part) = opening {
        part.write(out)?;
    }
    if let Some(part) = closing {
        let verb = match row.status {
            Status::Replied => "replied",
            Status::Cancelled => "withdrawn",
            Status::Retired => "retired",
            Status::Pending => return Ok(0),
        };
        writeln!(
            out,
            "{verb} by {}",
            heading(displayed(part.actor.as_bytes()))
        )?;
        part.write(out)?;
    }
    Ok(0)
}
