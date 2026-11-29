//! `POST /api/paste`: a clipboard image the page took from a paste event,
//! saved for the owner's draft by the TUI chat's own store
//! ([`crate::clipboard::save`]: a 0600 PNG under the orchestrator session's
//! `messages/`). `POST /api/paste/drop` removes one the draft let go of
//! before it was sent; a sent image stays.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::http::{self, Method, Response};
use super::state;
use crate::json::Value;

/// The path that drops a pasted image the draft no longer holds.
pub const DROP_PATH: &str = "/api/paste/drop";
/// The answer while no orchestrator is found to paste for.
pub const NO_ROUTE: &str = "no orchestrator route";
/// The answer to a drop of a path this listener did not save or already dropped.
pub const NOT_PASTED: &str = "not an image pasted here";
/// The saved images a listener remembers for a drop; past it the oldest is
/// forgotten, never removed.
const HELD: usize = 256;

/// The paste routes of a listener that sends to the orchestrator of `root`.
pub(crate) struct Pastes {
    root: PathBuf,
    held: Mutex<VecDeque<PathBuf>>,
}

impl Pastes {
    /// The paste routes for state root `root`, holding no image yet.
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            held: Mutex::new(VecDeque::new()),
        }
    }

    /// The answer of a paste route, or `None` when `path` is none of them.
    pub(crate) fn route(&self, method: Method, path: &str, body: &[u8]) -> Option<Response> {
        let post = method == Method::Post;
        match path {
            http::PASTE_PATH if post => Some(self.save(body)),
            DROP_PATH if post => Some(self.drop_held(body)),
            http::PASTE_PATH | DROP_PATH => Some(Response::refusal(405, http::reason(405))),
            _ => None,
        }
    }

    /// Save `body` as a pasted image of the current orchestrator's session.
    fn save(&self, body: &[u8]) -> Response {
        let Some(facts) = state::current_route(&self.root) else {
            return Response::refusal(409, NO_ROUTE);
        };
        match crate::clipboard::save(&facts.dir, body.to_vec()) {
            Ok(path) => {
                // The store saves only under a UTF-8 directory, so this is the path.
                let text = path.to_string_lossy().into_owned();
                let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
                remember(&mut held, path);
                Response::json(200, &Value::obj([("path", Value::str(text))]))
            }
            Err(words) => Response::refusal(400, &words),
        }
    }

    /// Remove the image whose path `body` names, if this listener saved it
    /// and has not dropped it yet. A file already gone is no error.
    fn drop_held(&self, body: &[u8]) -> Response {
        let named = match http::parse_json_body(body) {
            Ok(value) => value.get_str("path").map(str::to_owned),
            Err(status) => return Response::refusal(status, http::reason(status)),
        };
        let Some(named) = named else {
            return Response::refusal(400, http::reason(400));
        };
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = held.iter().position(|path| path == Path::new(&named)) else {
            return Response::refusal(404, NOT_PASTED);
        };
        if let Some(path) = held.remove(at) {
            let _ = std::fs::remove_file(path);
        }
        Response::json(200, &Value::obj([("dropped", Value::Bool(true))]))
    }
}

/// Remember `path` for a later drop; past [`HELD`] the oldest is forgotten,
/// its file kept.
fn remember(held: &mut VecDeque<PathBuf>, path: PathBuf) {
    held.push_back(path);
    if held.len() > HELD {
        held.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::PathBuf;

    use super::{DROP_PATH, HELD, Method, Pastes, http, remember};

    /// Each paste route answers any method but POST with 405, as every other
    /// API route does, and leaves every other path to the routes after it.
    #[test]
    fn the_paste_routes_refuse_every_method_but_post() {
        let pastes = Pastes::new(PathBuf::from("/nonexistent/ae-root"));
        for path in [http::PASTE_PATH, DROP_PATH] {
            let status = pastes
                .route(Method::Get, path, b"")
                .map(|response| response.status);
            assert_eq!(status, Some(405), "{path}");
        }
        assert!(pastes.route(Method::Post, "/api/state", b"").is_none());
    }

    /// The listener remembers the last `HELD` pasted images for a drop: the
    /// one past that forgets the oldest and keeps the count.
    #[test]
    fn the_drop_memory_keeps_the_last_held_images() {
        let image = |n: usize| PathBuf::from(format!("/m/img-{n}.png"));
        let mut held = VecDeque::new();
        for n in 0..HELD {
            remember(&mut held, image(n));
        }
        assert_eq!((held.len(), held.front()), (HELD, Some(&image(0))));
        remember(&mut held, image(HELD));
        assert_eq!(
            (held.len(), held.front(), held.back()),
            (HELD, Some(&image(1)), Some(&image(HELD)))
        );
    }
}
