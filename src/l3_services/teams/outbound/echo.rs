//! Which sessions mirror their whole chat, and which asks this bridge carried
//! itself: the two facts a row needs before it may be sent.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::teams::{Carried, Unreadable, journal_replayed};
use crate::telegram::Echoes;
use crate::telegram::routing::{RunningSession, Seat};
use crate::telegram::scope::Selector;

/// Which sessions mirror their whole chat. Every other session mirrors only
/// the answers to asks this bridge carried.
#[derive(Debug, Clone)]
pub(super) enum Admission {
    /// Every running session.
    All,
    /// Exactly these session directories.
    Only(BTreeSet<PathBuf>),
    /// No seat is proved: nobody mirrors a whole chat.
    Nobody,
}

impl Admission {
    /// The admission for one pass.
    pub(super) fn of(all: bool, also: &[String], seat: &Seat, running: &[RunningSession]) -> Self {
        if all {
            return Self::All;
        }
        let Seat::Held { dir, .. } = seat else {
            return Self::Nobody;
        };
        let mut dirs = BTreeSet::from([dir.clone()]);
        for item in also {
            let Some(selectors) = Selector::list(item) else {
                continue;
            };
            for selector in &selectors {
                let mut matches = running.iter().filter(|session| matches(selector, session));
                if let (Some(session), None) = (matches.next(), matches.next()) {
                    dirs.insert(session.dir.clone());
                }
            }
        }
        Self::Only(dirs)
    }

    /// Whether only carried answers of the session at `dir` pass.
    pub(super) fn replies_only(&self, dir: &Path) -> bool {
        match self {
            Self::All => false,
            Self::Only(dirs) => !dirs.contains(dir),
            Self::Nobody => true,
        }
    }
}

fn matches(selector: &Selector, session: &RunningSession) -> bool {
    match selector {
        Selector::Id(uuid) => session.session_id.eq_ignore_ascii_case(uuid),
        Selector::Name(name) => session.name == *name,
    }
}

/// Learn which carried asks of `session` the journal already holds, after the
/// log length of this pass is fixed: a row the ask became is then known as an
/// echo, never mirrored.
///
/// # Errors
/// The journal cannot be read strictly: no row of the session may be judged.
pub(super) fn observe(
    echoes: &Echoes,
    session: &RunningSession,
    carried: &[Carried],
) -> Result<(), Unreadable> {
    let id = session.session_id.to_ascii_lowercase();
    for record in carried {
        if record.dir != session.dir || !record.session_id.eq_ignore_ascii_case(&session.session_id)
        {
            continue;
        }
        if known(echoes, &id, &record.request_id) {
            continue;
        }
        if journal_replayed(&session.dir, &record.session_id, &record.request_id)? {
            remember(echoes, &id, &record.request_id);
        }
    }
    Ok(())
}

fn known(echoes: &Echoes, session_id: &str, request_id: &str) -> bool {
    echoes.lock().ok().is_some_and(|map| {
        map.get(session_id)
            .is_some_and(|ids| ids.contains(request_id))
    })
}

fn remember(echoes: &Echoes, session_id: &str, request_id: &str) {
    if let Ok(mut map) = echoes.lock() {
        map.entry(session_id.to_owned())
            .or_default()
            .insert(request_id.to_owned());
    }
}
