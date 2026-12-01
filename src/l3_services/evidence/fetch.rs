//! The evidence GET (#257 P2a): one request to the models.dev constant, no key, no proxy, no
//! redirect, bounded in time and bytes. A CHECKOUT may name a numeric loopback instead
//! (`AE_TEST_EVIDENCE_URL`); an installed core always asks the constant.

use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use super::modelsdev::MAX_BODY;
use crate::time::Timestamp;

/// The production endpoint.
const MODELS_URL: &str = "https://models.dev/models.json";

/// Name lookup bound.
const TIMEOUT_RESOLVE: Duration = Duration::from_secs(5);
/// TCP connect bound, and the bound of the TLS handshake that the first write starts.
const TIMEOUT_CONNECT: Duration = Duration::from_secs(5);
/// Response-head bound after the request is sent.
const TIMEOUT_RECV_RESPONSE: Duration = Duration::from_secs(15);
/// Whole-call ceiling. The phases before the request's first byte fit in it with room to spare.
pub(super) const TIMEOUT_GLOBAL: Duration = Duration::from_secs(20);

/// The longest entity tag kept, and the longest `Retry-After` read, in bytes.
const HEADER_MAX: usize = 256;

/// Why one attempt landed no usable answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// HTTP 429.
    Throttled,
    /// Any other status that is no answer.
    Status(u16),
    /// A configured timeout fired.
    Timeout,
    /// A 3xx, which is never followed.
    Redirected,
    /// Connect, DNS, TLS or socket failure.
    Transport,
    /// The answer passed a size limit.
    TooLarge,
    /// The answer is not what the source is measured to send.
    Malformed,
}

/// A failure, and the `Retry-After` text a 429 carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Refused {
    pub(super) failure: Failure,
    pub(super) retry_after: Option<String>,
}

impl From<Failure> for Refused {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            retry_after: None,
        }
    }
}

/// What one GET answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// A 200 with its body and its entity tag.
    Body { body: Vec<u8>, etag: Option<String> },
    /// A 304 with the entity tag it names. One that names an unusable tag is [`Failure::Malformed`].
    NotModified { etag: Option<String> },
}

/// Where the GET goes in `shape`: the production constant, or — in the CHECKOUT shape only — the
/// numeric loopback `AE_TEST_EVIDENCE_URL` names, so the hermetic suite never reaches a vendor.
///
/// # Errors
///
/// The override is set and names anything but a numeric loopback, the empty text included; only an
/// unset one means production.
pub(super) fn endpoint(shape: &crate::shape::Shape) -> Result<String, &'static str> {
    endpoint_with(shape, || {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: AE_TEST_EVIDENCE_URL keeps the hermetic suite off the vendor endpoint — CHECKOUT only"
        )]
        let raw = std::env::var_os("AE_TEST_EVIDENCE_URL");
        raw
    })
}

fn endpoint_with(
    shape: &crate::shape::Shape,
    read: impl FnOnce() -> Option<std::ffi::OsString>,
) -> Result<String, &'static str> {
    if !shape.honours_environment() {
        return Ok(MODELS_URL.to_owned());
    }
    let Some(raw) = read() else {
        return Ok(MODELS_URL.to_owned());
    };
    raw.into_string()
        .ok()
        .filter(|url| loopback(url))
        .ok_or("AE_TEST_EVIDENCE_URL names no numeric loopback")
}

/// Whether a stored result may name `url` as its endpoint.
pub(super) fn is_endpoint(url: &str) -> bool {
    url == MODELS_URL || loopback(url)
}

/// Whether `url` is plaintext on a numeric loopback, the one non-TLS endpoint: the address, an
/// optional numeric port, then the path or nothing, so no userinfo can move the host.
fn loopback(url: &str) -> bool {
    let rest = url.strip_prefix("http://").and_then(|rest| {
        rest.strip_prefix("127.0.0.1")
            .or_else(|| rest.strip_prefix("[::1]"))
    });
    let Some(rest) = rest else {
        return false;
    };
    let (port, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let numeric = port.strip_prefix(':').is_some_and(|port| {
        port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok()
    });
    (port.is_empty() || numeric) && path.bytes().all(|byte| byte.is_ascii_graphic())
}

/// **The FOURTH `ureq::Agent` construction site in this crate**, with the others' lock: no
/// proxy, no redirect, bounded timeouts, the pinned ring provider, and TLS for everything but a
/// loopback test endpoint.
fn agent(https_only: bool) -> ureq::Agent {
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(crypto)
        .build();
    let config = ureq::Agent::config_builder()
        .https_only(https_only)
        .proxy(None)
        .max_redirects(0)
        // A 4xx/5xx comes back as a response, so a 429 keeps its `Retry-After`.
        .http_status_as_error(false)
        .timeout_resolve(Some(TIMEOUT_RESOLVE))
        .timeout_connect(Some(TIMEOUT_CONNECT))
        .timeout_recv_response(Some(TIMEOUT_RECV_RESPONSE))
        .timeout_global(Some(TIMEOUT_GLOBAL))
        .tls_config(tls)
        .build();
    ureq::Agent::new_with_config(config)
}

/// GET `url`, conditional on `etag`, holding at most [`MAX_BODY`] bytes of the answer.
pub(super) fn get(url: &str, etag: Option<&str>) -> Result<Answer, Refused> {
    let mut request = agent(!loopback(url))
        .get(url)
        .header("Accept", "application/json");
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag);
    }
    let mut response = request.call().map_err(classify)?;
    let head = |name: &str| {
        let mut values = response.headers().get_all(name).iter();
        let value = values.next()?.to_str().ok()?;
        (values.next().is_none() && value.len() <= HEADER_MAX).then(|| value.to_owned())
    };
    let etag = head("etag").filter(|etag| is_etag(etag));
    match response.status().as_u16() {
        200 => {}
        // A tag that is there and cannot be read is no tag left out: it validates nothing.
        304 if etag.is_none() && response.headers().contains_key("etag") => {
            return Err(Failure::Malformed.into());
        }
        304 => return Ok(Answer::NotModified { etag }),
        429 => {
            return Err(Refused {
                failure: Failure::Throttled,
                retry_after: head("retry-after"),
            });
        }
        300..=399 => return Err(Failure::Redirected.into()),
        other => return Err(Failure::Status(other).into()),
    }
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_BODY as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|error| classify(error.into()))?;
    if body.len() > MAX_BODY {
        return Err(Failure::TooLarge.into());
    }
    Ok(Answer::Body { body, etag })
}

/// Map a `ureq::Error` to a class: a status and a 3xx come back as answers, never here. By value:
/// the error dies here, whatever text it carries.
#[allow(
    clippy::needless_pass_by_value,
    reason = "BY VALUE ON PURPOSE: the error dies here, so no caller can format it"
)]
fn classify(error: ureq::Error) -> Failure {
    match error {
        ureq::Error::Timeout(_) => Failure::Timeout,
        _ => Failure::Transport,
    }
}

/// One RFC 9110 entity tag of at most [`HEADER_MAX`] visible ASCII bytes.
pub(super) fn is_etag(text: &str) -> bool {
    let opaque = text
        .strip_prefix("W/")
        .unwrap_or(text)
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'));
    text.len() <= HEADER_MAX
        && opaque.is_some_and(|tag| tag.bytes().all(|b| b.is_ascii_graphic() && b != b'"'))
}

/// Whether two entity tags name one representation, by RFC 9110's weak comparison.
pub(super) fn same_etag(left: &str, right: &str) -> bool {
    left.strip_prefix("W/").unwrap_or(left) == right.strip_prefix("W/").unwrap_or(right)
}

/// Seconds from `now` a `Retry-After` value asks for: delta-seconds, or one of the three
/// RFC 9110 date forms. `None` for anything else.
pub(super) fn delay(value: &str, now: i64) -> Option<i64> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Some(value.parse().unwrap_or(i64::MAX));
    }
    Some(http_date(value, now)?.saturating_sub(now))
}

/// `Tue, 20 Oct 2026 08:00:00 GMT`, `Tuesday, 20-Oct-26 08:00:00 GMT` or
/// `Tue Oct 20 08:00:00 2026`.
fn http_date(text: &str, now: i64) -> Option<i64> {
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        [name, day, month, year, clock, "GMT"] if is_day_name(name.strip_suffix(',')?, 3) => {
            civil(year, month, day, clock)
        }
        [name, date, clock, "GMT"] if is_day_name(name.strip_suffix(',')?, usize::MAX) => {
            let mut parts = date.split('-');
            let (day, month, year) = (parts.next()?, parts.next()?, parts.next()?);
            if parts.next().is_some()
                || year.len() != 2
                || !year.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let year: i64 = year.parse().ok()?;
            let now = Timestamp::from_epoch(now).to_string();
            let (this, rest) = now.split_at_checked(4)?;
            let this: i64 = this.parse().ok()?;
            // The latest year of these two digits that is at most 50 years ahead, to the second.
            let ahead = format!("{:04}{rest}", this + 50);
            let century = this - this % 100;
            [100, 0, -100]
                .into_iter()
                .filter_map(|shift| {
                    civil(&format!("{:04}", century + shift + year), month, day, clock)
                })
                .find(|at| Timestamp::from_epoch(*at).to_string() <= ahead)
        }
        [name, month, day, clock, year] if is_day_name(name, 3) => {
            civil(year, month, &format!("{day:0>2}"), clock)
        }
        _ => None,
    }
}

/// Whether `text` is the name of a weekday, cut to its first `letters`.
fn is_day_name(text: &str, letters: usize) -> bool {
    const DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    DAYS.iter()
        .any(|day| day.chars().take(letters).eq(text.chars()))
}

/// The instant, when the words are one real date of the strict form [`Timestamp::parse`] reads.
fn civil(year: &str, month: &str, day: &str, clock: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS.iter().position(|name| *name == month)? + 1;
    Timestamp::parse(&format!("{year}-{month:02}-{day}T{clock}Z")).map(Timestamp::epoch)
}

#[cfg(test)]
mod driver_tests;
