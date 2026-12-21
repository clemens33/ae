//! The texts ae posts to Teams. Routing stays Telegram's; only the texts that
//! name a Telegram-only way out are translated here.

use crate::telegram::routing::{self, ANY_SEAT};

/// What a restart order and a malformed one are answered over Teams.
pub(super) const RESTART: &str =
    "restart is not available over Teams; use `ae orchestrator --restart`";

/// The `/help` answer over Teams: root posts only, no restart order.
const HELP: &str = "ae teams — each root post in this channel is asked in a session's shared chat:\n\
     • Plain text → the orchestrator, unless a session is selected.\n\
     • /use <session> → select a session; plain posts go to its chat. /use clear returns to the orchestrator.\n\
     • @session <msg> (or @session:seat <msg>) → ask that session's chat once.\n\
     /list\n\
     /quota — cached quota by account\n\
     /session <name|id-prefix> ask <seat> <msg>";

/// The local alert of a root that does not fit a list page alone.
pub(super) const ROOT_TOO_LARGE: &str = "a channel root is too large to read";

/// Translate one answer routing rendered for Telegram.
pub(super) fn translate(text: &str) -> String {
    if text == routing::HELP {
        return HELP.to_owned();
    }
    if text == routing::RESTART_USAGE {
        return RESTART.to_owned();
    }
    text.replace(routing::RECOVERY_HINT, RESTART)
}

/// The answer to `/use <session> [seat]`.
pub(super) fn selected(session: &str, agent: &str) -> String {
    let seat = if agent == ANY_SEAT {
        String::new()
    } else {
        format!(", seat {agent}")
    };
    format!("Selected: {session}{seat}. Plain posts ask its chat until /use clear.")
}

/// The answer to `/use clear`.
pub(super) fn cleared() -> String {
    "Selection cleared — plain posts ask the orchestrator again.".to_owned()
}

/// A carry whose delivery could not be confirmed: never carried again.
pub(super) fn uncertain(session: &str) -> String {
    format!(
        "ae could not confirm that your post reached {session}. It was not sent again: check the \
         session before you repeat it."
    )
}

/// A carry refused until its bound.
pub(super) fn give_up(session: &str, tries: u64) -> String {
    format!("ae could not deliver your post to {session} after {tries} tries. Nothing was sent.")
}

/// A carry whose pinned incarnation is gone.
pub(super) fn gone(session: &str) -> String {
    format!(
        "{session} was restarted or stopped before your post was delivered. Nothing was sent; \
         post it again to ask the running session."
    )
}

/// A carry that fell below the horizon before it landed.
pub(super) fn too_old(session: &str) -> String {
    format!(
        "ae stopped retrying your post to {session}: it is older than one day. Nothing was sent."
    )
}

/// One notice per episode of bodies ae does not ask.
pub(super) fn nonplain() -> String {
    "ae asks only plain one-line text under 20000 characters. Posts with attachments, images, \
     cards, line breaks or no text were not asked."
        .to_owned()
}
