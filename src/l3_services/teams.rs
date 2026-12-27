//! The gateway client for one configured Teams channel. It has only three
//! operations: prove the account, list roots, and create a root message.

mod decide;
#[cfg(test)]
pub(crate) mod gateway_fixture;
mod outbound;
mod settings;
mod wire;
mod worker;

pub use outbound::{
    CURSOR_FILE, OutboundError, OutboundNotice, OutboundPass, OutboundStatus, Pumps, TOLD_FILE,
    rebaseline,
};
pub use settings::{Settings, SettingsError, load_settings, parse_target};
pub use wire::{cursor_matches, read_envelope};
pub use worker::{
    Carried, Carry, Cycle, Effects, Live, Notice, OpenError, OwnerPlace, Resolution, ResolveError,
    Status, Unreadable, UnresolvedView, Verdict, Worker, journal_claimed, journal_replayed,
    read_unresolved,
};
pub use worker::{ReachView, reach_line, read_halts, read_reach};
#[doc(hidden)]
pub use worker::{
    parse_binding, parse_halt, parse_held, parse_intent, parse_nonce, parse_record, parse_scan,
    parse_seen, parse_selection, parse_sent_ids, render_binding, render_halt, render_held,
    render_intent, render_nonce, render_record, render_scan, render_seen, render_sent_ids,
};

use std::fmt;
use std::io::{self, Read as _};
use std::sync::Arc;
use std::time::Duration;
#[cfg(not(test))]
use std::time::Instant;

use crate::json::Value;
use settings::Key;
use wire::{RESPONSE_CAP, list_result, result_id, result_page, tool_result};

const PROOF_TTL: Duration = Duration::from_hours(6);
/// The list page sizes of one window: the first, then the size after each
/// page the gateway cut. Each cut halves the size, down to one root.
pub(crate) const LIST_TOPS: [u8; 4] = [10, 5, 2, 1];
const TIMEOUT_CONNECT: Duration = Duration::from_secs(10);
const TIMEOUT_RESPONSE: Duration = Duration::from_secs(45);
const TIMEOUT_GLOBAL: Duration = Duration::from_secs(75);

/// The string-free classification of a gateway or local refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Auth,
    Account,
    Target,
    RateLimited(u64),
    InvalidArgument,
    HostileCursor,
    KeyCustody,
    RefusedUnknown,
    Connect,
    Timeout,
    Transport,
    Malformed,
    /// A list page whose inner text ended before it was complete: the
    /// gateway cut it.
    Cut,
    TooLarge,
    Rpc,
    Http(u16),
    OutboundOnly,
}

/// The phase in which a failure arose. A failed profile cannot have sent a
/// post, regardless of what happened to the profile request itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Profile,
    List,
    Send,
    Preflight,
}

/// The worker's halt or rate-hold disposition. Persistence and notices are
/// owned by the worker, which applies the disposition before any later call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    Auth,
    Send,
    Target,
    Account,
    Rate(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub phase: Op,
}

impl Failure {
    /// Whether a requested send is proven not to have reached Graph.
    #[must_use]
    pub const fn is_not_sent(self) -> bool {
        !matches!(self.phase, Op::Send)
            || matches!(
                self.kind,
                FailureKind::Auth
                    | FailureKind::Account
                    | FailureKind::Target
                    | FailureKind::RateLimited(_)
                    | FailureKind::InvalidArgument
                    | FailureKind::Connect
            )
    }

    /// The pure halt decision, independent of the worker's durable state.
    #[must_use]
    pub const fn halt_for(self) -> Option<Halt> {
        match self.kind {
            FailureKind::Auth | FailureKind::KeyCustody => Some(Halt::Auth),
            FailureKind::Account => Some(Halt::Account),
            FailureKind::Target | FailureKind::HostileCursor => Some(Halt::Target),
            FailureKind::RateLimited(seconds) => Some(Halt::Rate(seconds)),
            FailureKind::RefusedUnknown => Some(Halt::Send),
            FailureKind::InvalidArgument if matches!(self.phase, Op::List) => Some(Halt::Target),
            _ => None,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Teams {:?}: {:?}", self.phase, self.kind)
    }
}

impl std::error::Error for Failure {}

/// One root-message page. Items remain typed JSON for the inbound worker.
pub struct Page {
    pub items: Vec<Value>,
    pub truncated: bool,
    pub cursor: Option<String>,
}

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("item_count", &self.items.len())
            .field("truncated", &self.truncated)
            .finish_non_exhaustive()
    }
}

struct Proof {
    key: Key,
    checked_at: Duration,
}

/// Owns the sole target and the account proof for the current key. Requests
/// are serial so a proof and the key used for its next call cannot diverge.
pub struct Client {
    settings: Settings,
    agent: ureq::Agent,
    proof: Option<Proof>,
    #[cfg(not(test))]
    started: Instant,
    #[cfg(test)]
    elapsed: Duration,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Client { configured }")
    }
}

#[derive(Clone, Copy)]
enum TargetCall<'a> {
    List(Option<&'a str>, u8),
    Send(&'a str),
}

impl Client {
    /// Construct the locked agent for validated settings. No wire call occurs
    /// until an operation requests an account proof.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        let agent = locked_agent(https_only(&settings));
        Self {
            settings,
            agent,
            proof: None,
            #[cfg(not(test))]
            started: Instant::now(),
            #[cfg(test)]
            elapsed: Duration::ZERO,
        }
    }

    /// The same immutable settings for the worker's routing and binding.
    #[must_use]
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Force a fresh profile-only account check, also used to clear auth.
    ///
    /// # Errors
    /// A failed key custody, account proof, or gateway profile call.
    pub fn check_account(&mut self) -> Result<(), Failure> {
        let key = self.read_key()?;
        self.prove_account(key).map(drop)
    }

    /// List one page of the configured channel at the first page size.
    ///
    /// # Errors
    /// As [`Client::list_top`].
    pub fn list(&mut self, cursor: Option<&str>) -> Result<Page, Failure> {
        self.list_top(cursor, LIST_TOPS[0])
    }

    /// List one page of at most `top` roots of the configured channel.
    /// Inbound must be enabled by the allow-list, and each continuation must
    /// match the configured pair.
    ///
    /// # Errors
    /// A local refusal, failed account proof or list response. A page whose
    /// inner text the gateway cut is [`FailureKind::Cut`].
    pub(crate) fn list_top(&mut self, cursor: Option<&str>, top: u8) -> Result<Page, Failure> {
        let tool = self
            .settings
            .list_tool
            .clone()
            .filter(|_| !self.settings.allowed_user_ids().is_empty())
            .ok_or(Failure {
                kind: FailureKind::OutboundOnly,
                phase: Op::Preflight,
            })?;
        if cursor.is_some_and(|cursor| {
            !cursor_matches(cursor, &self.settings.team, &self.settings.channel)
        }) {
            return Err(Failure {
                kind: FailureKind::HostileCursor,
                phase: Op::Preflight,
            });
        }
        let key = self.checked_key()?;
        let context = if cursor.is_some() {
            "list continuation page"
        } else {
            "list first page"
        };
        let value = self.call(
            &key,
            &tool,
            self.target_args(TargetCall::List(cursor, top)),
            context,
            Op::List,
        )?;
        result_page(&value).map_err(|kind| Failure {
            kind,
            phase: Op::List,
        })
    }

    /// Post one text root to the configured channel and return its created id.
    ///
    /// # Errors
    /// A local refusal, failed account proof, or send failure. Only the typed
    /// not-sent classes are safe for the worker to retry automatically.
    pub fn send(&mut self, content: &str) -> Result<String, Failure> {
        let key = self.checked_key()?;
        let value = self.call(
            &key,
            &self.settings.send_tool,
            self.target_args(TargetCall::Send(content)),
            "post one row",
            Op::Send,
        )?;
        result_id(&value).map_err(|kind| Failure {
            kind,
            phase: Op::Send,
        })
    }

    // The target pair is inserted exactly here. All other fields have fixed
    // names; only the content or opaque continuation is supplied by a caller.
    fn target_args(&self, operation: TargetCall<'_>) -> Value {
        let mut args = vec![
            ("team_id".to_owned(), Value::str(&self.settings.team)),
            ("channel_id".to_owned(), Value::str(&self.settings.channel)),
        ];
        match operation {
            TargetCall::List(cursor, top) => {
                args.push(("top".to_owned(), Value::Num(i64::from(top))));
                if let Some(cursor) = cursor {
                    args.push(("cursor".to_owned(), Value::str(cursor)));
                }
            }
            TargetCall::Send(content) => {
                args.push(("content".to_owned(), Value::str(content)));
                args.push(("content_type".to_owned(), Value::str("text")));
            }
        }
        Value::Obj(args)
    }

    fn read_key(&mut self) -> Result<Key, Failure> {
        if let Some(key) = self.settings.key() {
            Ok(key)
        } else {
            self.proof = None;
            Err(custody_failure())
        }
    }

    fn checked_key(&mut self) -> Result<Key, Failure> {
        let key = self.read_key()?;
        if self.proof.as_ref().is_some_and(|proof| {
            proof.key == key && self.now().saturating_sub(proof.checked_at) < PROOF_TTL
        }) {
            return Ok(key);
        }
        self.prove_account(key)
    }

    fn prove_account(&mut self, key: Key) -> Result<Key, Failure> {
        self.proof = None;
        let value = self.call(
            &key,
            &self.settings.profile_tool,
            Value::Obj(vec![]),
            "profile account",
            Op::Profile,
        )?;
        let id = result_id(&value).map_err(|kind| Failure {
            kind,
            phase: Op::Profile,
        })?;
        if id != self.settings.account_id {
            return Err(Failure {
                kind: FailureKind::Account,
                phase: Op::Profile,
            });
        }
        // Profile may take seconds. Never use a key that changed while the
        // account proof was in flight, even if the proved id was correct.
        let latest = self.read_key()?;
        if latest != key {
            return Err(custody_failure());
        }
        self.proof = Some(Proof {
            key,
            checked_at: self.now(),
        });
        Ok(latest)
    }

    fn now(&self) -> Duration {
        #[cfg(not(test))]
        {
            self.started.elapsed()
        }
        #[cfg(test)]
        {
            self.elapsed
        }
    }

    #[cfg(test)]
    fn advance_clock_for_test(&mut self, by: Duration) {
        self.elapsed = self.elapsed.saturating_add(by);
    }

    fn call(
        &self,
        key: &Key,
        tool: &str,
        args: Value,
        context: &str,
        phase: Op,
    ) -> Result<Value, Failure> {
        let request = self.request(tool, args, context).render();
        // Only a list page can be cut and read again at a smaller size.
        let decode = if phase == Op::List {
            list_result
        } else {
            tool_result
        };
        let result = self
            .exchange(key, &request)
            .and_then(|text| decode(&text, tool));
        result.map_err(|kind| Failure { kind, phase })
    }

    fn request(&self, tool: &str, args: Value, context: &str) -> Value {
        let mut wrapper = vec![
            (self.settings.tool_arg.clone(), Value::str(tool)),
            (self.settings.args_arg.clone(), args),
        ];
        if let Some(name) = &self.settings.query_arg {
            wrapper.push((
                name.clone(),
                Value::str("ae teams bridge: relay one configured channel"),
            ));
        }
        if let Some(name) = &self.settings.context_arg {
            wrapper.push((name.clone(), Value::str(context)));
        }
        Value::obj([
            ("jsonrpc", Value::str("2.0")),
            ("id", Value::Num(1)),
            ("method", Value::str("tools/call")),
            (
                "params",
                Value::obj([
                    ("name", Value::str(&self.settings.call_tool)),
                    ("arguments", Value::Obj(wrapper)),
                ]),
            ),
        ])
    }

    fn exchange(&self, key: &Key, request: &str) -> Result<String, FailureKind> {
        let response = self
            .agent
            .post(&self.settings.endpoint)
            .header("x-api-key", &key.header)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .send(request.as_bytes())
            .map_err(transport_failure)?;
        read_response(response)
    }
}

const fn custody_failure() -> Failure {
    Failure {
        kind: FailureKind::KeyCustody,
        phase: Op::Preflight,
    }
}

#[cfg(not(test))]
const fn https_only(_: &Settings) -> bool {
    true
}

// The loader's only plaintext exception is numeric loopback in unit tests.
#[cfg(test)]
fn https_only(settings: &Settings) -> bool {
    !settings.endpoint.starts_with("http://")
}

fn locked_agent(https_only: bool) -> ureq::Agent {
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(crypto)
        .build();
    let config = ureq::Agent::config_builder()
        .https_only(https_only)
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .max_idle_connections(0)
        .http_status_as_error(false)
        .timeout_resolve(Some(TIMEOUT_CONNECT))
        .timeout_connect(Some(TIMEOUT_CONNECT))
        .timeout_recv_response(Some(TIMEOUT_RESPONSE))
        .timeout_global(Some(TIMEOUT_GLOBAL))
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

// The pinned ureq TCP connector raises ConnectionRefused in its connect loop.
// A stale pooled socket is excluded by the agent above. All other I/O and TLS
// errors are ambiguous, because the request may already have been written.
#[allow(
    clippy::needless_pass_by_value,
    reason = "the potentially sensitive transport error is consumed here"
)]
fn transport_failure(error: ureq::Error) -> FailureKind {
    match error {
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => {
            FailureKind::Connect
        }
        ureq::Error::Io(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
            FailureKind::Connect
        }
        ureq::Error::Timeout(_) => FailureKind::Timeout,
        _ => FailureKind::Transport,
    }
}

fn response_sse(headers: &ureq::http::HeaderMap) -> Result<bool, FailureKind> {
    let all = headers.get_all("content-type");
    let mut values = all.iter();
    let content_type = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .ok_or(FailureKind::Malformed)?;
    if values.next().is_some() {
        return Err(FailureKind::Malformed);
    }
    if content_type.eq_ignore_ascii_case("text/event-stream") {
        Ok(true)
    } else if content_type.eq_ignore_ascii_case("application/json") {
        Ok(false)
    } else {
        Err(FailureKind::Malformed)
    }
}

fn body_failure(error: &io::Error) -> FailureKind {
    if error.kind() == io::ErrorKind::TimedOut
        || error
            .get_ref()
            .and_then(|error| error.downcast_ref::<ureq::Error>())
            .is_some_and(|error| matches!(error, ureq::Error::Timeout(_)))
    {
        FailureKind::Timeout
    } else {
        FailureKind::Transport
    }
}

fn read_response(mut response: ureq::http::Response<ureq::Body>) -> Result<String, FailureKind> {
    match response.status().as_u16() {
        401 => return Err(FailureKind::Auth),
        200 => {}
        status => return Err(FailureKind::Http(status)),
    }
    let sse = response_sse(response.headers())?;
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(RESPONSE_CAP as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|error| body_failure(&error))?;
    read_envelope(&body, sse)
}

#[cfg(test)]
mod tests;
