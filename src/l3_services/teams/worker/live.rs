//! The real effects beside the wire: the session's shared chat, the strict
//! journal sensor and the quota answer.

use std::path::{Path, PathBuf};

use super::{Effects, Unreadable};
use crate::events::{self, Event, RoutingMember};
use crate::store::{self, SourceRead};
use crate::telegram::bridge::SharedChat;
use crate::telegram::inbound::{Origin, Submit, Submitted};
use crate::telegram::routing::{self, Target};

/// The journal of `dir`, read strictly: every complete line a record, no
/// partial last line, valid UTF-8. Absent reads as empty.
fn strict_events(dir: &Path) -> Result<Vec<Event>, Unreadable> {
    let bytes = match store::open(dir).events_source() {
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Absent => return Ok(Vec::new()),
        SourceRead::Invalid(_) | SourceRead::Unreadable(_) => return Err(Unreadable),
    };
    let text = String::from_utf8(bytes).map_err(|_| Unreadable)?;
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(Unreadable);
    }
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| Event::parse_line(line).map_err(|_| Unreadable))
        .collect()
}

/// Whether `dir`'s journal records the console ask `id` for the incarnation
/// `session_id`: the one proof that a recovered carry happened.
///
/// # Errors
/// The journal cannot be read strictly.
pub fn journal_replayed(dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
    Ok(strict_events(dir)?.iter().any(|event| {
        event.actor == crate::tracked::CONSOLE_SINK
            && event.action == "ask"
            && event.reference.as_deref() == Some(id)
            && matches!(&event.target_session_id, RoutingMember::Value(sid) if sid == session_id)
    }))
}

/// Whether any opening in `dir`'s journal already carries the request `id`.
///
/// # Errors
/// The journal cannot be read strictly.
pub fn journal_claimed(dir: &Path, id: &str) -> Result<bool, Unreadable> {
    Ok(strict_events(dir)?.iter().any(|event| {
        events::opens_request(&event.action) && event.reference.as_deref() == Some(id)
    }))
}

/// The effects a running bridge uses: the shared chat by the console's own
/// admission, the strict journal sensor, and the stored quota.
#[derive(Debug)]
pub struct Live {
    chat: SharedChat,
    home: PathBuf,
    config: PathBuf,
}

impl Live {
    /// The effects under the ae state root `root`, reading quota with the
    /// user's `home` and global `config`.
    #[must_use]
    pub fn new(root: PathBuf, home: PathBuf, config: PathBuf) -> Self {
        Self {
            chat: SharedChat {
                root,
                echoes: crate::telegram::Echoes::default(),
            },
            home,
            config,
        }
    }
}

impl Submit for Live {
    fn submit(&self, target: &Target, text: &str, origin: &Origin) -> Submitted {
        self.chat.submit(target, text, origin)
    }
}

impl Effects for Live {
    fn replayed(&self, dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
        journal_replayed(dir, session_id, id)
    }

    fn claimed(&self, dir: &Path, id: &str) -> Result<bool, Unreadable> {
        journal_claimed(dir, id)
    }

    fn quota(&self, now: i64) -> String {
        let sessions = self.chat.root.join("sessions");
        let inputs = crate::quota::Inputs {
            home: Some(&self.home),
            global: Some(&self.config),
            local: None,
            sessions: Some(&sessions),
            now,
        };
        routing::render_quota(&crate::quota::view_stored(&inputs))
    }
}
