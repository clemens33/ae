//! The public `send` helper: the chokepoint every other helper and several
//! `ae`-internal paths exec into, composed, DELIVERED and recorded by the core
//! — the paste included ([`crate::deliver`]).
//!
//! `send [--cross-session] <target> <message…>`: fewer than two operand words
//! is usage; a blank message is refused. The EVENT's fields come from the
//! caller's environment and nowhere else — this is the contract the
//! `ask`/`review`/`reply` fallback
//! bodies, `ae cancel`, the watchdog's `nudge` and the telegram bridge all exec
//! `send` under: `AE_SENDER_OVERRIDE` names the actor (the explicit, never
//! ambient, door for callers with no pane); `_AE_EVENT_ACTION` (else `send`),
//! `_AE_EVENT_REF` (else the `[ae-…]`/`[review-…]` id found in the text, else
//! none), `_AE_EVENT_SUMMARY` (else the text) and the four routing members
//! `_AE_EVENT_ACTOR_SLOT`/`_ACTOR_SESSION`/`_TARGET_SLOT`/`_TARGET_SESSION`,
//! each present in the event only when non-empty. With no override the actor is
//! the pane's verified stamp, and `human` when there is no pane. No NEW
//! authority exists: nothing on the argv names an actor, and nothing in the
//! environment selects how the body finishes.
//!
//! The default summary is of what was DELIVERED, not of what was typed: the
//! framed text — provenance envelope, newline, message — is what the finisher
//! sees, so the envelope leads a pane send's summary and counts against its
//! cap, while a sink's is recorded before framing and stays bare. The framed
//! text comes back from the delivery in hand rather than being read out of the
//! record it wrote. See [`delivered_summary`]. The text is handed raw to
//! [`crate::tracked::event_line`], which renders it for the action in two arms
//! — flattened and capped at 200, or, under `_AE_EVENT_ACTION=chat`, lines and
//! tabs kept under the 3500 cap.
//!
//! A plain send (the `send` action) that exits 0 prints one receipt line on
//! stdout ([`receipt_line`]). A caller that names another action in
//! `_AE_EVENT_ACTION` reads stdout as a protocol and gets no receipt.
//!
//! An external sink (`telegram:*`, `discord:*`, `ae:compact:*`) is event-only.
//! Any other target is resolved and delivered by [`crate::deliver`] —
//! dead-pane guard, provenance envelope (which takes the same
//! `AE_SENDER_OVERRIDE` when it is set), body store, per-target lock, busy
//! deferral, submit verification — which prints every loud line itself. An
//! abandonment, the one pre-paste refusal with a deferral behind it, records
//! a diagnostic [`crate::tracked::ABANDONED_ACTION`] event naming which half
//! held, and so does a notice whose pointer was pasted but never proven on
//! screen; every other pre-paste refusal records nothing. A confirmed delivery
//! is followed by the ONE event under
//! [`crate::store::SessionStore::append_event`]'s locked, synced transaction;
//! an unconfirmed delivery records the same event with its uncertainty marked.
//! An event that could not be written after either outcome is reported as
//! exactly that gap and exits non-zero.
mod recover;

use std::io::{self, Write};
use std::path::Path;

use crate::deliver;
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::store;
use crate::time::Timestamp;
use crate::tracked::{self, EventFields};
use crate::watchdog::{owed_action, retryable_target};

/// The usage text.
pub const USAGE: &str = "Usage: send [--cross-session] <agent-name|pane-id|@session:agent> <message>\n  Examples: send lead \"hello\"\n           send --cross-session @my-feature:lead \"hello\"\n";

/// The default action.
pub const ACTION: &str = "send";

/// The receipt of a plain send that exits 0; another action's caller reads
/// stdout as a protocol.
fn receipt_line(
    out: &mut impl Write,
    action: &str,
    target: &str,
    pane: Option<&str>,
    (advice, outcome): (&str, &str),
) {
    if action == ACTION {
        outcome_line(out, ACTION, target, pane, (advice, outcome));
    }
}

/// The one stdout line of a delivering helper that exits 0: its verb, the
/// recipient, its pane when one was pasted into, what the sender should know
/// ([`crate::tracked::Receipt::advice`]) and the outcome in the words
/// `relay` prints. A closed stdout is ignored: the delivery is already
/// recorded, and a failing exit would invite a second paste.
pub(crate) fn outcome_line(
    out: &mut impl Write,
    verb: &str,
    target: &str,
    pane: Option<&str>,
    (advice, outcome): (&str, &str),
) {
    let pane = pane.map_or_else(String::new, |pane| format!(" (pane {pane})"));
    let gap = if advice.is_empty() { "" } else { " " };
    let _ = writeln!(
        out,
        "{verb} to {target}{pane}:{gap}{advice} outcome: {outcome}"
    );
}

/// Machine-readable stdout for watchdog turns proven refused before input.
/// The watchdog retries only this exact marker.
pub(crate) const RETRYABLE_MARKER: &str = "ae-send: retryable-before-submit";

/// A wake, probe or overview spends its reservation even before Enter.
pub(crate) const PASTE_HELD_MARKER: &str = "ae-send: paste-held";

/// The helper flags an unproved watchdog paste or a direct overview or
/// limit probe or API retry that may still be in the box after an attempted submit.
/// The watchdog tells the owner once.
pub(crate) const STAGED_MARKER: &str = "ae-send: left-in-composer";

/// The stdout line of a continuation recovery that pressed nothing and asks
/// for another cycle. Any other unconfirmed recovery ends with the human.
pub(crate) const RECOVERY_HELD_MARKER: &str = "ae-send: recovery-held";

/// What the argv said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Whether the caller states that the human explicitly authorized a
    /// cross-session delivery.
    pub cross_session: bool,
    /// The target as typed.
    pub target: String,
    /// The message: the remaining words joined by one space (`"$*"`).
    pub message: String,
}

/// A refused argv: [`USAGE`] to stderr, the usage exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage;

/// Parse the argv after the meta directory: fewer than two words is usage.
///
/// # Errors
///
/// [`Usage`].
pub fn parse(tail: &[String]) -> Result<Parsed, Usage> {
    let (cross_session, tail) = tracked::split_cross_session_flag(tail);
    match tail {
        [target, message @ ..] if !message.is_empty() => Ok(Parsed {
            cross_session,
            target: target.clone(),
            message: message.join(" "),
        }),
        _ => Err(Usage),
    }
}

/// The event-field contract, as read off the caller's environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Env {
    /// `AE_SENDER_OVERRIDE`.
    pub sender_override: Option<String>,
    /// Whether `AE_SENDER_OVERRIDE` is set at all, empty or not UTF-8 included:
    /// a report to the orchestrator refuses every override.
    pub sender_override_set: bool,
    /// `_AE_EVENT_ACTION`.
    pub action: Option<String>,
    /// `_AE_EVENT_REF`.
    pub reference: Option<String>,
    /// `_AE_EVENT_SUMMARY`.
    pub summary: Option<String>,
    /// `_AE_EVENT_OVERVIEW`: the key of the fleet overview the watchdog's turn
    /// carries.
    pub overview: Option<String>,
    /// `_AE_EVENT_ACTOR_SLOT`, or empty.
    pub actor_slot: String,
    /// `_AE_EVENT_ACTOR_SESSION`, or empty.
    pub actor_session: String,
    /// `_AE_EVENT_TARGET_SLOT`, or empty.
    pub target_slot: String,
    /// `_AE_EVENT_TARGET_SESSION`, or empty.
    pub target_session: String,
    /// The private expected-seat members `_AE_EXPECT_SLOT`, `_AE_EXPECT_LAUNCH` and
    /// `_AE_EXPECT_LEGACY`, raw: unset is `None`, and a set value keeps its exact
    /// bytes, empty included, so a supplied member is never mistaken for an absent one.
    pub expect: [Option<std::ffi::OsString>; 3],
}

/// The expected seat the private members name (#218 P1): `_AE_EXPECT_SLOT` plus
/// exactly one of `_AE_EXPECT_LAUNCH=<exact token>` or `_AE_EXPECT_LEGACY=1` (a
/// positively absent launch, returned as `""`). No member set is no expectation;
/// any other combination, an empty or non-UTF-8 value, or a legacy value other than
/// `1` is unusable and refuses: it never falls back to the unexpected path.
///
/// ```
/// use ae::send::{expectation, Env};
///
/// let env = |slot: Option<&str>, launch: Option<&str>, legacy: Option<&str>| Env {
///     expect: [slot, launch, legacy].map(|v| v.map(Into::into)),
///     ..Env::default()
/// };
/// assert_eq!(expectation(&Env::default()), Ok(None));
/// assert_eq!(expectation(&env(Some("main"), Some(" 1 "), None)), Ok(Some(("main", " 1 "))));
/// assert_eq!(expectation(&env(Some("main"), None, Some("1"))), Ok(Some(("main", ""))));
/// assert!(expectation(&env(Some("main"), None, None)).is_err());
/// assert!(expectation(&env(None, Some("tok"), None)).is_err());
/// assert!(expectation(&env(Some("main"), Some("tok"), Some("1"))).is_err());
/// assert!(expectation(&env(Some("main"), None, Some("2"))).is_err());
/// assert!(expectation(&env(Some("main"), Some(""), None)).is_err());
/// assert!(expectation(&env(Some(""), None, Some("1"))).is_err());
/// ```
///
/// # Errors
///
/// The reason a supplied expectation is unusable.
pub fn expectation(env: &Env) -> Result<Option<(&str, &str)>, &'static str> {
    /// A set member's exact text; empty or non-UTF-8 is unusable, never unset.
    fn text(value: Option<&std::ffi::OsStr>) -> Result<Option<&str>, ()> {
        value
            .map(|raw| raw.to_str().filter(|text| !text.is_empty()).ok_or(()))
            .transpose()
    }
    let [slot, launch, legacy] = env.expect.each_ref().map(Option::as_deref);
    if slot.is_none() && launch.is_none() && legacy.is_none() {
        return Ok(None);
    }
    let unusable = "its expected seat members are incomplete, conflicting or malformed";
    match (text(slot), text(launch), text(legacy)) {
        (Ok(Some(slot)), Ok(Some(token)), Ok(None)) => Ok(Some((slot, token))),
        (Ok(Some(slot)), Ok(None), Ok(Some("1"))) => Ok(Some((slot, ""))),
        _ => Err(unusable),
    }
}

/// The first `[ae-…]` or `[review-…]`
/// bracket in `text` whose id is one or more of `A-Za-z0-9._:-`, or `None`.
///
/// ```
/// use ae::send::extract_req_id;
///
/// assert_eq!(extract_req_id("[ae-20260827T1Z-abcd] done").as_deref(), Some("ae-20260827T1Z-abcd"));
/// assert_eq!(extract_req_id("re [review-x.y:z] and [ae-2]").as_deref(), Some("review-x.y:z"));
/// assert_eq!(extract_req_id("[aex-1] [ae-] [ae-1"), None);
/// ```
#[must_use]
pub fn extract_req_id(text: &str) -> Option<String> {
    let is_id_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-');
    for (start, _) in text.match_indices('[') {
        let after = &text[start + 1..];
        let Some(rest) = after
            .strip_prefix("ae-")
            .or_else(|| after.strip_prefix("review-"))
        else {
            continue;
        };
        let run = rest.chars().take_while(|c| is_id_char(*c)).count();
        let id_end = rest
            .char_indices()
            .nth(run)
            .map_or(rest.len(), |(index, _)| index);
        if run > 0 && rest[id_end..].starts_with(']') {
            let prefix_len = after.len() - rest.len();
            return Some(after[..prefix_len + id_end].to_owned());
        }
    }
    None
}

/// The actor: the explicit override, else the pane's display ref, else
/// `human`.
#[must_use]
pub fn actor(env: &Env, display: &str) -> String {
    match env.sender_override.as_deref() {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ if display.is_empty() => "human".to_owned(),
        _ => display.to_owned(),
    }
}

/// Who the provenance ENVELOPE names — the explicit override, else the pane's
/// verified stamp, else nobody.
///
/// Deliberately NOT [`actor`], whose `human` fallback belongs to the EVENT.
/// The envelope's blank is `unverified`, because bare is the human's signature:
/// they type raw and never mark anything, so a helper-delivered message that
/// could not bind its caller must be marked unverified rather than promoted to
/// look like the human. That asymmetry is the whole authority model.
///
/// ```
/// use ae::send::{Env, envelope_sender};
///
/// let bridge = Env { sender_override: Some("telegram".into()), ..Env::default() };
/// assert_eq!(envelope_sender(&bridge, "cl:lead"), "telegram");
/// assert_eq!(envelope_sender(&Env::default(), "cl:lead"), "cl:lead");
/// assert_eq!(envelope_sender(&Env::default(), ""), "", "no claim to make");
/// ```
#[must_use]
pub fn envelope_sender<'a>(env: &'a Env, display: &'a str) -> &'a str {
    match env.sender_override.as_deref() {
        Some(name) if !name.is_empty() => name,
        _ => display,
    }
}

/// The event's action, ref and summary, resolved from the environment and the
/// message, resolved BEFORE the paste — the shape a sink records.
#[must_use]
pub fn fields(env: &Env, message: &str) -> (String, String, String) {
    let action = env
        .action
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ACTION.to_owned());
    let reference = env
        .reference
        .clone()
        .filter(|value| !value.is_empty())
        .or_else(|| extract_req_id(message))
        .unwrap_or_default();
    let summary = env
        .summary
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| message.to_owned());
    (action, reference, summary)
}

/// The summary of a delivered pane send, raw: an explicit `_AE_EVENT_SUMMARY`
/// as given, else the text the entry pasted, for [`crate::tracked::event_line`]
/// to render for the action.
fn delivered_summary(env: &Env, framed: &str) -> String {
    match env.summary.as_deref().filter(|value| !value.is_empty()) {
        Some(explicit) => explicit.to_owned(),
        None => framed.to_owned(),
    }
}

/// The environment a delivery that still runs a HELPER is given: the action and
/// ref the body store names the recovery file after (the ref only when there is
/// one — an empty variable would read as none anyway), and the caller's
/// explicit override when it gave one, so the envelope names the same actor the
/// event does.
#[must_use]
pub fn delivery_env<'a>(
    env: &'a Env,
    action: &'a str,
    reference: &'a str,
) -> Vec<(&'a str, &'a str)> {
    let mut pairs = vec![("_AE_EVENT_ACTION", action)];
    if !reference.is_empty() {
        pairs.push(("_AE_EVENT_REF", reference));
    }
    if let Some(name) = env
        .sender_override
        .as_deref()
        .filter(|name| !name.is_empty())
    {
        pairs.push(("AE_SENDER_OVERRIDE", name));
    }
    pairs
}

/// Whether this call is the brief-retry leg rather than a send.
///
/// It is answered BEFORE the blank refusal and before anything is resolved,
/// because the leg ignores this argv's message entirely: the brief's text and
/// the actor its provenance names are read from the seat's durable record
/// ([`crate::brief_retry`]). So the action selects the leg and nothing else,
/// and forging it can at most re-fire a brief the spawner already authorized.
fn is_brief_retry(env: &Env) -> bool {
    env.action.as_deref() == Some(crate::brief_retry::RETRY_ACTION)
}

/// Send end to end.
///
/// # Errors
///
/// Only a failure to write `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
pub fn run(
    dir: &Path,
    tail: &[String],
    env: &Env,
    display: &str,
    caller_session: &str,
    own_session: &str,
    now: Timestamp,
    defer: std::time::Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let words = Words {
        display,
        caller_session,
        own_session,
    };
    run_with_seat(dir, tail, env, &words, now, defer, None, out, err)
}

/// The caller words of a send: who sends, from which session, for the
/// session the helper serves.
pub(crate) struct Words<'a> {
    /// The sender's display.
    pub(crate) display: &'a str,
    /// The caller's session, or empty.
    pub(crate) caller_session: &'a str,
    /// The session the helper serves.
    pub(crate) own_session: &'a str,
}

/// [`run`] for a caller that may be the proved orchestrator seat: `seat`
/// admits a target in another session without the flag, and is bound to the
/// resolved target and requested before the delivery.
///
/// # Errors
///
/// Only a failure to write `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
#[allow(
    clippy::too_many_lines,
    reason = "the helper's straight-line order, one step per paragraph; the brief-retry leg and the auto reseat trigger are single branches at its head"
)]
pub(crate) fn run_with_seat(
    dir: &Path,
    tail: &[String],
    env: &Env,
    words: &Words<'_>,
    now: Timestamp,
    defer: std::time::Duration,
    seat: Option<&mut tracked::Dispatch>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (display, caller_session, own_session) =
        (words.display, words.caller_session, words.own_session);
    let Ok(parsed) = parse(tail) else {
        write!(err, "{USAGE}")?;
        return Ok(EXIT_USAGE);
    };
    if let Some(refusal) = tracked::console_target_refusal(ACTION, &parsed.target)
        .or_else(|| tracked::orchestrator_target_refusal(ACTION, &parsed.target))
    {
        write!(err, "{refusal}")?;
        return Ok(EXIT_USAGE);
    }
    // A proved seat's send is a plain send: the three private legs below answer
    // the watchdog's own helper calls, which carry no seat, and an action word
    // in the seat's environment selects none of them.
    let private = seat.is_none();
    if private && is_brief_retry(env) {
        return crate::brief_retry::run(dir, &parsed.target, own_session, now, out, err);
    }
    // The auto reseat trigger, answered here for the brief retry's reason: the
    // action selects the trigger, which re-derives every fact it acts on.
    if private && env.action.as_deref() == Some(crate::autoreseat::ATTEMPT_ACTION) {
        return crate::autoreseat::leg::trigger(dir, &parsed.target, own_session, now, err);
    }
    let _scope = store::binding::begin(dir);
    // The continuation recovery: the action selects it, and it re-derives the
    // obligation, the body and the composer's proof.
    if private && env.action.as_deref() == Some(crate::watchdog::AUTO_RESEAT_RECOVER_ACTION) {
        return recover::run(dir, &parsed.target, own_session, env, now, out, err);
    }
    // The session-notice leg: the action selects it, and it re-derives what
    // is due and the text from the journal and the meta.
    if private && env.action.as_deref() == Some(crate::session_notice::TRIGGER_ACTION) {
        let interval = env.summary.as_deref();
        let expect = expectation(env);
        return crate::session_notice::run(dir, &parsed.target, own_session, interval, expect, err);
    }
    if tracked::is_blank(&parsed.message) {
        write!(err, "{}", tracked::refusal(ACTION))?;
        return Ok(EXIT_FAILED);
    }
    let (action, reference, summary) = fields(env, &parsed.message);
    let actor = actor(env, display);
    let caller_session = if caller_session.is_empty() {
        own_session
    } else {
        caller_session
    };
    tracked::pin_route(dir, caller_session, own_session, &parsed.target);
    let mut event = EventFields {
        ts: now,
        actor: &actor,
        action: &action,
        target: &parsed.target,
        reference: &reference,
        actor_slot: &env.actor_slot,
        actor_session: &env.actor_session,
        target_slot: &env.target_slot,
        target_session: &env.target_session,
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: &summary,
        body_file: "",
    };
    if tracked::is_external(&parsed.target) {
        // An event-only sink: record and exit, pasting nothing and storing
        // nothing.
        if let Err(why) = store::open(dir).append_event(&tracked::event_line(&event)) {
            writeln!(err, "ae: {action} to {} not recorded: {why}", parsed.target)?;
            return Ok(EXIT_FAILED);
        }
        receipt_line(out, &action, &parsed.target, None, ("", "recorded"));
        return Ok(0);
    }
    let (resolved, server) = match tracked::resolve_on(&parsed.target, own_session, dir) {
        Ok(resolved) => resolved,
        Err(why) => {
            if action == ACTION
                && let Some(hint) = tracked::recovery(dir, own_session, &parsed.target, &why)
            {
                writeln!(err, "{hint}")?;
            } else if action == ACTION
                && let tracked::ResolveError::NotFound { agents, .. } = &why
                && !agents.is_empty()
            {
                writeln!(
                    err,
                    "{}; its roster is {}",
                    why.message(),
                    agents.join(", ")
                )?;
            } else {
                writeln!(err, "{}", why.message())?;
            }
            if action == ACTION {
                writeln!(err, "{}", tracked::NOT_PASTED)?;
            } else if retryable_target(&action) {
                writeln!(out, "{RETRYABLE_MARKER}")?;
            }
            return Ok(EXIT_FAILED);
        }
    };
    tracked::pin_participant(dir, &resolved.session, own_session);
    if tracked::refuse_cross_session(
        dir,
        ACTION,
        parsed.cross_session || seat.is_some(),
        &parsed.target,
        &parsed.message,
        &resolved,
        &actor,
        &env.actor_slot,
        caller_session,
        now,
        err,
    )? {
        return Ok(EXIT_FAILED);
    }
    if let Err(why) = store::binding::check() {
        writeln!(
            err,
            "ae: {action} refused because {why}, so nothing was typed"
        )?;
        return Ok(EXIT_FAILED);
    }
    let mut seat = seat;
    if let Some(seat) = seat.as_deref_mut() {
        seat.bind(&parsed.target, &resolved.session);
    }
    let cross_session = resolved.session != caller_session;
    let target_name = if resolved.agent.is_empty() {
        parsed.target.clone()
    } else {
        resolved.agent.clone()
    };
    let sender = envelope_sender(env, display);
    let qualified = if action == ACTION && env.sender_override.is_none() {
        tracked::qualified_sender(display, words.caller_session, &resolved.session)
    } else {
        None
    };
    let request = deliver::Request {
        dir,
        server: &server,
        pane: &resolved.pane,
        logged_target: &target_name,
        target_session: &resolved.session,
        pane_slot: &resolved.slot,
        own_session,
        action: &action,
        reference: &reference,
        actor: qualified.as_deref().unwrap_or(sender),
        body: &parsed.message,
        shape: deliver::Shape::Send,
        defer,
        composed: crate::tool::Composed::NONE,
    };
    event.target = &target_name;
    if cross_session {
        event.actor_session = caller_session;
        event.target_slot = &resolved.slot;
        event.target_session = &resolved.session;
    }
    let (delivery, lost) = tracked::deliver_expected(
        &request,
        &resolved,
        (expectation(env), None),
        seat,
        tracked::Pins::default(),
        None,
        err,
    )?;
    write_retryable_marker(&action, &delivery, out)?;
    // A refusal by the expected seat itself is booked once, by its `refused` record:
    // never an attempt of the action the helper carried (#218 P1). Any other
    // failure, under a matching expectation too, keeps its ordinary record.
    if lost && matches!(delivery, Err(deliver::Failure::Refused { .. })) {
        return Ok(EXIT_FAILED);
    }
    let cross = cross_session.then_some(tracked::CrossSession {
        caller: caller_session,
        target: &resolved.session,
    });
    let receipt = tracked::Receipt::of(&delivery, false);
    let outcome = receipt.word();
    let check = format!("peek {} 40", crate::words::shell_quote(&parsed.target));
    let told = (action == ACTION).then_some((own_session, check.as_str()));
    let what = format!("to {target_name}");
    let record =
        |delivery, err: &mut Vec<u8>| record_send_delivery(dir, &event, delivery, env, cross, err);
    let told_of = (action.as_str(), what.as_str(), target_name.as_str());
    let code = tracked::record_told(told, told_of, receipt, delivery, record, err)?;
    if code == 0 {
        let advice = receipt.advice(&target_name);
        let words = (advice.as_str(), outcome);
        receipt_line(out, &action, &target_name, Some(&resolved.pane), words);
    }
    Ok(code)
}

// ---- the report to the orchestrator ----------------------------------------

/// The most a report's body may hold: the bound a console body already keeps
/// ([`crate::reply::CONSOLE_BODY_CAP`]), so `ae brief` reads every report
/// whole.
pub const REPORT_BODY_CAP: usize = 65_536;

/// Whether `parsed` is a report: a send to exactly
/// [`tracked::ORCHESTRATOR_DISPLAY`], answered by the shell before any other
/// leg of the send helper.
#[must_use]
pub fn is_report(parsed: &Parsed) -> bool {
    parsed.target == tracked::ORCHESTRATOR_DISPLAY
}

/// The refusal of a report that its words and the environment alone decide,
/// before any pane is read: the text and the exit status. A report names its
/// sender by its own pane, so every `AE_SENDER_OVERRIDE` is refused; it goes to
/// the orchestrator of this ae home, so it takes no `--cross-session`.
#[must_use]
pub fn report_refused_words(parsed: &Parsed, env: &Env) -> Option<(String, u8)> {
    let target = tracked::ORCHESTRATOR_DISPLAY;
    if env.sender_override_set {
        return Some((
            format!(
                "ae: send to {target} REFUSED — a report names its sender by its own pane, so AE_SENDER_OVERRIDE is refused. Nothing was recorded.\n"
            ),
            EXIT_USAGE,
        ));
    }
    if parsed.cross_session {
        return Some((
            format!(
                "ae: send to {target} REFUSED — a report goes to the orchestrator of this ae home and takes no --cross-session. Nothing was recorded.\n"
            ),
            EXIT_USAGE,
        ));
    }
    if tracked::is_blank(&parsed.message) {
        return Some((tracked::refusal(ACTION), EXIT_FAILED));
    }
    let size = parsed.message.len();
    (size > REPORT_BODY_CAP).then(|| {
        (
            format!(
                "ae: send to {target} REFUSED — a report holds at most {REPORT_BODY_CAP} bytes, this one {size}. Nothing was recorded.\n"
            ),
            EXIT_FAILED,
        )
    })
}

/// What a report says when its caller is refused, by the reason of the one
/// check the wait shares ([`crate::state::role_refusal`]).
#[must_use]
pub(crate) const fn report_refusal_words(refusal: crate::state::RoleRefusal) -> &'static str {
    use crate::state::RoleRefusal;
    match refusal {
        RoleRefusal::NotAtHome => {
            "ae: send to ae/orchestrator not recorded: this pane is not proved to belong to the session this helper serves. Run the send helper of your own session."
        }
        RoleRefusal::HoldsRole => {
            "ae: send to ae/orchestrator not recorded: this session holds the orchestrator role, so it does not report to itself."
        }
        RoleRefusal::NotLeadPair => {
            "ae: send to ae/orchestrator not recorded: only the lead pair of a session reports to the orchestrator. Send the result to your owner instead."
        }
    }
}

/// What a report says when the calling pane names no proven seat.
pub const REPORT_NO_IDENTITY: &str = "ae: send to ae/orchestrator not recorded: this pane is not a proved ae seat. Report from your own ae pane.";

/// What a report says when no orchestrator runs to read it.
pub const REPORT_NO_ORCHESTRATOR: &str = "ae: send to ae/orchestrator not recorded: no orchestrator is running, so nobody would read this report. Tell the human with say.";

/// The stderr line of a recorded report when ae could not prove that the role
/// is held and running. One line, whatever `why` holds.
#[must_use]
pub fn unproven_report_warning(why: &str) -> String {
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "ae: warning: send to ae/orchestrator: {}. The report is recorded; the orchestrator reads it only while it runs.",
        why.trim_end_matches('.')
    )
}

/// Record a report of the admitted seat `agent` at `slot`: its whole body in
/// this session's `messages/`, then ONE `send` row to
/// [`tracked::ORCHESTRATOR_DISPLAY`] in this session's own journal, under a
/// fresh `report-` id. Nothing is resolved or pasted and no other journal is
/// touched: the orchestrator's watchdog reads the row. No `_AE_EVENT_*` member
/// is read.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the admitted seat, the words, the clock and the entropy, spelled out"
)]
pub fn report(
    dir: &Path,
    agent: &str,
    slot: &str,
    message: &str,
    now: Timestamp,
    entropy: u64,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let target = tracked::ORCHESTRATOR_DISPLAY;
    let _scope = store::binding::begin(dir);
    let id = tracked::request_id(tracked::REPORT_PREFIX, now, entropy);
    let body_file = match deliver::store_body(dir, &id, ACTION, message) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(why) => {
            writeln!(err, "ae: send to {target} not recorded: {why}")?;
            return Ok(EXIT_FAILED);
        }
    };
    let event = EventFields {
        ts: now,
        actor: agent,
        action: ACTION,
        target,
        reference: &id,
        actor_slot: slot,
        actor_session: "",
        target_slot: "",
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: message,
        body_file: &body_file,
    };
    if let Err(why) = store::open(dir).append_event(&tracked::event_line(&event)) {
        writeln!(err, "ae: send to {target} not recorded: {why}")?;
        return Ok(EXIT_FAILED);
    }
    receipt_line(out, ACTION, target, None, ("", "recorded"));
    Ok(0)
}

/// The same watchdog rule decides both the marker and the refusal advice.
pub(crate) fn retryable(action: &str, failure: &deliver::Failure) -> bool {
    use crate::watchdog::{
        API_RETRY_ACTION, AUTO_RESEAT_NOTICE_ACTION, DESK_TICK_ACTION, SWEEP_NUDGE_ACTION,
    };
    if matches!(failure, deliver::Failure::Refused { .. })
        && matches!(action, "quota-advisory" | "quota-checkpoint")
    {
        return false;
    }
    (retryable_target(action)
        || matches!(
            action,
            AUTO_RESEAT_NOTICE_ACTION | API_RETRY_ACTION | SWEEP_NUDGE_ACTION | DESK_TICK_ACTION
        ))
        && (matches!(failure, deliver::Failure::Abandoned { .. })
            || pre_paste_reason(failure).is_some())
}

/// The marker the watchdog's retries key on.
///
/// Watchdog-owned notices carry it: the quota advisory, the checkpoint
/// ask a seat gets when its scope enters the Low band, and the `dead-notice`
/// that tells a spawner its worker died (#211), plus the automatic reseat
/// continuation and the orchestrator's overview and desk-stale turns, which
/// hold a desk-stale claim. Each caller owns its retry rule. The marker proves
/// the helper refused before the paste, so a caller can safely reopen a claim.
fn write_retryable_marker(
    action: &str,
    delivery: &Result<deliver::Delivered, deliver::Failure>,
    out: &mut impl Write,
) -> io::Result<()> {
    use crate::watchdog::{API_RETRY_ACTION, LIMIT_PROBE_ACTION, SWEEP_NUDGE_ACTION};
    use deliver::Failure::{Unconfirmed, Unproved};
    let Err(failure) = delivery else {
        return Ok(());
    };
    if matches!(
        action,
        crate::watchdog::LIMIT_WAKE_ACTION | LIMIT_PROBE_ACTION | SWEEP_NUDGE_ACTION
    ) && matches!(failure, deliver::Failure::Held { .. })
    {
        writeln!(out, "{PASTE_HELD_MARKER}")?;
    }
    if retryable(action, failure) {
        writeln!(out, "{RETRYABLE_MARKER}")?;
    }
    if matches!(failure, Unproved { .. })
        || matches!(failure, Unconfirmed { notice: false, .. })
            && matches!(
                action,
                SWEEP_NUDGE_ACTION | LIMIT_PROBE_ACTION | API_RETRY_ACTION
            )
    {
        writeln!(out, "{STAGED_MARKER}")?;
    }
    Ok(())
}

/// What joins a refused challenge's summary to its reason — how a reader tells
/// a challenge that painted nothing from one that reached the pane.
pub(crate) const REFUSED_PRE_PASTE: &str = "; refused pre-paste: ";

/// Why a watchdog challenge, moved nudge or quiet-period wake was refused
/// BEFORE its paste — only for the failures that prove nothing reached the
/// pane and record nothing of their own. `None` for any other action, for a
/// paste that may have landed, and for a refusal the journal already carries
/// (`delivery-abandoned`, unconfirmed).
fn refused_before_paste(action: &str, failure: &deliver::Failure) -> Option<&'static str> {
    if !crate::watchdog::reach::PRE_PASTE_ACTIONS.contains(&action) {
        return None;
    }
    pre_paste_reason(failure)
}

fn pre_paste_reason(failure: &deliver::Failure) -> Option<&'static str> {
    match failure {
        deliver::Failure::DeadPane => Some("dead pane"),
        deliver::Failure::Unproven { .. } => Some("pane not proven live"),
        deliver::Failure::Obscured => Some("pane foreground hidden"),
        deliver::Failure::Storage => Some("body not stored"),
        deliver::Failure::Lock => Some("target lock held"),
        deliver::Failure::NoticeRefused { .. } => Some("notice not composed"),
        deliver::Failure::NotComposed { .. } => Some("input box left"),
        deliver::Failure::Refused {
            stage: deliver::Stage::BeforeInput,
            ..
        } => Some("seat not current"),
        deliver::Failure::Refused { .. }
        | deliver::Failure::Abandoned { .. }
        | deliver::Failure::Paste { .. }
        | deliver::Failure::Unstaged { .. }
        | deliver::Failure::Held { .. }
        | deliver::Failure::Unproved { .. }
        | deliver::Failure::Unconfirmed { .. }
        | deliver::Failure::Gone { .. }
        | deliver::Failure::Steered { .. } => None,
    }
}

/// What the operator does about an unconfirmed paste.
const fn unconfirmed_advice(unproved: bool) -> &'static str {
    if unproved {
        "its composer is left to the owner."
    } else {
        "look at the pane first; re-send only if the text is not there."
    }
}

/// The overview key of the watchdog's own overview turn, for its row. Any
/// other value names nothing.
fn carried_overview<'a>(env: &'a Env, fields: &EventFields<'_>) -> Option<&'a str> {
    let turn = matches!(
        fields.action,
        crate::watchdog::SWEEP_NUDGE_ACTION | crate::watchdog::AUTO_RESEAT_NOTICE_ACTION
    );
    env.overview
        .as_deref()
        .filter(|key| turn && crate::events::overview_hash(key).is_some())
        .filter(|_| fields.actor == crate::watchdog::WATCHDOG_ACTOR)
}

/// Every other refused delivery has already said what happened and where the
/// body is; only a watchdog challenge refused before its paste is recorded, as
/// an unconfirmed attempt of that challenge, which both episode folds count
/// toward `undelivered_max` (#148).
fn record_refused_challenge(
    dir: &Path,
    event: &EventFields<'_>,
    failure: &deliver::Failure,
    err: &mut impl Write,
) -> io::Result<()> {
    let (action, target) = (event.action, event.target);
    let Some(why) = refused_before_paste(action, failure) else {
        return Ok(());
    };
    let summary = format!("{}{REFUSED_PRE_PASTE}{why}", event.summary);
    let line = tracked::unconfirmed_event_line(&EventFields {
        summary: &summary,
        ..*event
    });
    if let Err(why) = store::open(dir).append_event(&line) {
        writeln!(
            err,
            "ae: {action} to {target} was refused but its record was not emitted: {why}"
        )?;
    }
    Ok(())
}

/// Keep the first refusal and, when later, the first proof of a draft.
fn refusal_recorded(dir: &Path, event: &EventFields<'_>, held: deliver::DeferHeld) -> bool {
    if event.actor != crate::watchdog::WATCHDOG_ACTOR
        || event.reference.is_empty()
        || !owed_action(event.action)
    {
        return false;
    }
    let Ok(rows) = crate::watchdog::login::ledger(store::open(dir).events_source()) else {
        return false;
    };
    let draft = matches!(
        held,
        deliver::DeferHeld::ComposerOccupied | deliver::DeferHeld::OccupiedAndViewed
    );
    crate::watchdog::refusal_recorded(&rows, event.action, event.target, event.reference, |row| {
        !draft || deliver::draft_refusal(row)
    })
}

/// Record a send after its body was delivered or its submit was left
/// unconfirmed. A notice proof failure is not an ambiguous submit — nothing
/// was submitted — so it is a failed delivery with a `delivery-abandoned`
/// diagnostic, never the success action and never the pending shape.
fn record_send_delivery(
    dir: &Path,
    event: &EventFields<'_>,
    delivery: Result<deliver::Delivered, deliver::Failure>,
    env: &Env,
    cross_session: Option<tracked::CrossSession<'_>>,
    err: &mut impl Write,
) -> io::Result<u8> {
    let action = event.action;
    let target_name = event.target;
    let unproved = matches!(delivery, Err(deliver::Failure::Unproved { .. }));
    let (body_file, framed, verification, unconfirmed) = match delivery {
        Ok(delivered) => (
            delivered.body_file,
            delivered.framed,
            delivered.verification,
            false,
        ),
        Err(
            deliver::Failure::Unconfirmed {
                body_file,
                framed,
                notice: false,
            }
            | deliver::Failure::Unproved { body_file, framed },
        ) => (
            body_file,
            framed,
            deliver::DeliveryVerification::Verified,
            true,
        ),
        Err(deliver::Failure::Held { body_file }) => {
            let named = EventFields {
                body_file: &body_file,
                ..*event
            };
            return tracked::record_held(dir, &named, cross_session, None, &[], err);
        }
        Err(deliver::Failure::Abandoned { held }) => {
            // The one pre-paste refusal with a deferral behind it: it records
            // the diagnostic, naming which half held.
            if refusal_recorded(dir, event, held) {
                return Ok(EXIT_FAILED);
            }
            return tracked::record_abandoned_delivery(dir, event, held, err);
        }
        Err(deliver::Failure::Unconfirmed {
            body_file,
            notice: true,
            ..
        }) => {
            let named = EventFields {
                body_file: &body_file,
                ..*event
            };
            return tracked::record_unproven_notice(dir, &named, err);
        }
        Err(failure) => {
            record_refused_challenge(dir, event, &failure, err)?;
            return Ok(EXIT_FAILED);
        }
    };
    let mut summary = delivered_summary(env, &framed);
    if unproved {
        summary.insert_str(0, tracked::UNPROVED_SUMMARY_PREFIX);
    }
    let fields = EventFields {
        summary: &summary,
        body_file: &body_file,
        ..*event
    };
    let line = if let Some(key) = carried_overview(env, &fields) {
        tracked::overview_event_line(
            &fields,
            key,
            verification.unverifiable_marker(),
            unconfirmed,
        )
    } else if unconfirmed && cross_session.is_some() {
        tracked::cross_session_unconfirmed_event_line(&fields)
    } else if unconfirmed {
        tracked::unconfirmed_event_line(&fields)
    } else {
        tracked::delivery_event_line(&fields, verification, cross_session.is_some())
    };
    if let Err(why) = tracked::append_delivery_event(dir, &line, cross_session) {
        let landed = if unconfirmed { "pasted" } else { "delivered" };
        writeln!(
            err,
            "ae: {action} to {target_name} was {landed} but its event was not emitted: {why}"
        )?;
        return Ok(EXIT_FAILED);
    }
    if unconfirmed {
        let advice = unconfirmed_advice(unproved);
        writeln!(
            err,
            "ae: {action} to {target_name} recorded as unconfirmed; {advice}"
        )?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::{
        Env, EventFields, Parsed, RETRYABLE_MARKER, STAGED_MARKER, Usage, actor, delivered_summary,
        delivery_env, envelope_sender, extract_req_id, fields, parse, record_send_delivery,
        write_retryable_marker,
    };
    use crate::deliver::DeferHeld;
    use crate::time::Timestamp;

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    /// Every delivery failure, and the reason its record names when the
    /// refused delivery is a watchdog challenge — `None` where none is written.
    fn refusals() -> [(crate::deliver::Failure, Option<&'static str>); 11] {
        use crate::deliver::Failure;
        let body = || "/b".to_owned();
        [
            (Failure::DeadPane, Some("dead pane")),
            (Failure::Obscured, Some("pane foreground hidden")),
            (
                Failure::Unproven { body_file: body() },
                Some("pane not proven live"),
            ),
            (Failure::Storage, Some("body not stored")),
            (Failure::Lock, Some("target lock held")),
            (
                Failure::NoticeRefused { body_file: body() },
                Some("notice not composed"),
            ),
            (
                Failure::NotComposed {
                    body_file: body(),
                    blocker: None,
                },
                Some("input box left"),
            ),
            (
                Failure::Abandoned {
                    held: DeferHeld::ComposerOccupied,
                },
                None,
            ),
            (Failure::Paste { body_file: body() }, None),
            (
                Failure::Unconfirmed {
                    body_file: body(),
                    framed: "x".to_owned(),
                    notice: true,
                },
                None,
            ),
            (
                Failure::Gone {
                    body_file: body(),
                    stage: crate::deliver::Stage::Pasted,
                    liveness: crate::deliver::PaneLiveness::Dead,
                },
                None,
            ),
        ]
    }

    /// Record one refused `action` delivery to `lead` in an isolated ledger,
    /// asserting its failed exit; the records of `action` it left there.
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn refused(
        action: &str,
        summary: &str,
        failure: crate::deliver::Failure,
        tag: usize,
    ) -> Vec<crate::events::Event> {
        let dir = std::env::temp_dir().join(format!(
            "ae-send-refused-{}-{action}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let event = EventFields {
            ts: Timestamp::parse("2026-08-27T07:05:00Z").expect("the timestamp parses"),
            actor: "watchdog",
            action,
            target: "lead",
            reference: "launch-1",
            actor_slot: "",
            actor_session: "s",
            target_slot: "main",
            target_session: "s",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary,
            body_file: "",
        };
        let code = record_send_delivery(
            &dir,
            &event,
            Err(failure),
            &Env::default(),
            None,
            &mut Vec::new(),
        )
        .expect("the refusal is handled");
        assert_eq!(code, 1, "{action}/{tag}: a refusal keeps its failed exit");
        let ledger = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        ledger
            .lines()
            .map(|line| crate::events::Event::parse_line(line).expect("a record"))
            .filter(|record| record.action == action)
            .collect()
    }

    /// The attempts the episode fold of the state a challenge `action` asks
    /// about counts, over that declaration followed by `records`.
    fn folded_attempts(action: &str, mut records: Vec<crate::events::Event>) -> u32 {
        use crate::watchdog::{DoneProgress, WaitProgress, WaitState};
        let state = if action == "done-challenge" {
            "done"
        } else {
            "blocked"
        };
        let mut events = vec![crate::events::Event::parse_line(&format!(
            r#"{{"ts":"2026-08-27T07:00:00Z","actor":"lead","action":"state","ref":"{state}","actor_slot":"main","actor_session":"s"}}"#
        ))
        .expect("the declaration parses")];
        events.append(&mut records);
        let now = Timestamp::parse("2026-08-27T07:30:00Z").expect("the timestamp parses");
        let launch = Some("launch-1");
        let done =
            crate::watchdog::done_progress(&events, "s", "main", "lead", launch, now, 300, 2);
        let wait = crate::watchdog::wait_progress(
            &events,
            "s",
            "main",
            "lead",
            launch,
            now,
            300,
            2,
            WaitState::Blocked,
        );
        match (done, wait) {
            (DoneProgress::ChallengeDue { attempts, .. }, _)
            | (_, WaitProgress::ChallengeDue { attempts, .. }) => attempts,
            other => panic!("{action}: {other:?}"),
        }
    }

    /// #148: a watchdog challenge refused BEFORE its paste is journaled as an
    /// unconfirmed attempt of that challenge — for exactly the failures that
    /// prove nothing reached the pane and record nothing of their own — and
    /// that very line is an attempt to its episode fold. Every other action
    /// and every other failure writes no challenge record.
    #[test]
    fn a_challenge_refused_before_its_paste_is_an_attempt_the_folds_count() {
        for (action, summary) in [
            ("done-challenge", "confirmation 1/2"),
            ("wait-challenge", "blocked confirmation 1/2"),
            ("send", "hello"),
            ("quota-advisory", "quota"),
        ] {
            for (tag, (failure, why)) in refusals().into_iter().enumerate() {
                let records = refused(action, summary, failure, tag);
                let Some(why) = why.filter(|_| action.ends_with("-challenge")) else {
                    assert!(records.is_empty(), "{action}/{tag}: no challenge record");
                    continue;
                };
                assert_eq!(records.len(), 1, "{action}/{tag}");
                let expected = format!("[unconfirmed] {summary}; refused pre-paste: {why}");
                assert_eq!(records[0].summary.as_deref(), Some(expected.as_str()));
                assert_eq!(records[0].reference.as_deref(), Some("launch-1"));
                assert_eq!(
                    folded_attempts(action, records),
                    1,
                    "{action}/{tag}: counted"
                );
            }
        }
    }

    /// A quiet-period wake refused before its paste (a pane that died after
    /// the cycle's capture, among others) is journaled as that wake's
    /// unconfirmed, refused record, for exactly the failures that prove
    /// nothing reached the pane; that record paints nothing. Every other
    /// failure keeps its own record or none.
    #[test]
    fn a_quiet_wake_refused_before_its_paste_is_on_the_record() {
        use crate::watchdog::quietbound::WAKE_ACTION;
        let summary = "working until 2026-08-27T07:05:00Z expired: hp gate";
        for (tag, (failure, why)) in refusals().into_iter().enumerate() {
            let records = refused(WAKE_ACTION, summary, failure, tag);
            let Some(why) = why else {
                assert!(records.is_empty(), "{tag}: no refused wake record");
                continue;
            };
            assert_eq!(records.len(), 1, "{tag}");
            let expected = format!("[unconfirmed] {summary}; refused pre-paste: {why}");
            assert_eq!(records[0].summary.as_deref(), Some(expected.as_str()));
            assert_eq!(
                crate::watchdog::last_watchdog_delivery(&records, "s", "main", "lead"),
                None,
                "{tag}: a refused wake paints nothing"
            );
        }
    }

    #[test]
    fn held_turns_spend_their_reservations_without_a_retry_marker() {
        use crate::watchdog::{LIMIT_PROBE_ACTION, LIMIT_WAKE_ACTION, SWEEP_NUDGE_ACTION};
        let held = crate::deliver::Failure::Held {
            body_file: "saved".to_owned(),
        };
        let result = Err(held);
        for action in [LIMIT_WAKE_ACTION, LIMIT_PROBE_ACTION, SWEEP_NUDGE_ACTION] {
            let mut out = Vec::new();
            write_retryable_marker(action, &result, &mut out).expect("marker output");
            assert_eq!(
                out,
                format!("{}\n", super::PASTE_HELD_MARKER).as_bytes(),
                "{action}"
            );
        }
        let mut out = Vec::new();
        write_retryable_marker("send", &result, &mut out).expect("ordinary send");
        assert!(out.is_empty());
    }

    #[test]
    fn quota_retry_marker_names_only_proven_pre_submit_refusals() {
        for failure in [
            crate::deliver::Failure::DeadPane,
            crate::deliver::Failure::Obscured,
            crate::deliver::Failure::Lock,
            crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            },
        ] {
            let delivery: Result<crate::deliver::Delivered, crate::deliver::Failure> = Err(failure);
            let mut out = Vec::new();
            write_retryable_marker("quota-advisory", &delivery, &mut out)
                .expect("the marker writes");
            assert_eq!(out, format!("{RETRYABLE_MARKER}\n").as_bytes());
        }

        let paste: Result<crate::deliver::Delivered, crate::deliver::Failure> =
            Err(crate::deliver::Failure::Paste {
                body_file: "/m/body".to_owned(),
            });
        let mut out = Vec::new();
        write_retryable_marker("quota-advisory", &paste, &mut out)
            .expect("the marker check writes");
        assert!(out.is_empty(), "transport ambiguity is never retried");

        let refused: Result<crate::deliver::Delivered, crate::deliver::Failure> =
            Err(crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            });
        write_retryable_marker("send", &refused, &mut out).expect("the public send stays silent");
        assert!(out.is_empty(), "ordinary send stdout remains unchanged");
    }

    #[test]
    fn the_checkpoint_ask_retries_on_the_same_proven_refusals_as_the_advisory() {
        // The watchdog's two quota notices share ONE retry rule, because they
        // share one delivery path and one failure vocabulary. Only the ACTION
        // tells them apart, and the ask is the second name this predicate
        // answers to — without it a busy seat loses its checkpoint ask for good.
        for failure in [
            crate::deliver::Failure::DeadPane,
            crate::deliver::Failure::Obscured,
            crate::deliver::Failure::Lock,
            crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            },
        ] {
            let delivery: Result<crate::deliver::Delivered, crate::deliver::Failure> = Err(failure);
            let mut out = Vec::new();
            write_retryable_marker("quota-checkpoint", &delivery, &mut out)
                .expect("the marker writes");
            assert_eq!(
                out,
                format!("{RETRYABLE_MARKER}\n").as_bytes(),
                "a proven pre-submit refusal of the ask is retryable"
            );
        }

        let paste: Result<crate::deliver::Delivered, crate::deliver::Failure> =
            Err(crate::deliver::Failure::Paste {
                body_file: "/m/body".to_owned(),
            });
        let mut out = Vec::new();
        write_retryable_marker("quota-checkpoint", &paste, &mut out)
            .expect("the marker check writes");
        assert!(
            out.is_empty(),
            "an ambiguous paste is never retried, ask or advisory"
        );

        // The predicate names only exact actions. A neighbour that merely
        // starts the same way is not one of them.
        let refused: Result<crate::deliver::Delivered, crate::deliver::Failure> =
            Err(crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            });
        write_retryable_marker("quota-checkpoint-dropped", &refused, &mut out)
            .expect("an unrelated action stays silent");
        assert!(out.is_empty(), "an unrelated action carries no marker");
    }

    #[test]
    fn the_dead_notice_retries_on_the_same_proven_refusals_as_the_quota_notices() {
        // #211: the spawner's notice shares the quota notices' one retry rule,
        // because it shares their delivery path and failure vocabulary.
        for failure in [
            crate::deliver::Failure::DeadPane,
            crate::deliver::Failure::Obscured,
            crate::deliver::Failure::Lock,
            crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            },
        ] {
            let delivery: Result<crate::deliver::Delivered, crate::deliver::Failure> = Err(failure);
            let mut out = Vec::new();
            write_retryable_marker("dead-notice", &delivery, &mut out).expect("the marker writes");
            assert_eq!(
                out,
                format!("{RETRYABLE_MARKER}\n").as_bytes(),
                "a proven pre-submit refusal of the notice is retryable"
            );
        }

        let paste: Result<crate::deliver::Delivered, crate::deliver::Failure> =
            Err(crate::deliver::Failure::Paste {
                body_file: "/m/body".to_owned(),
            });
        let mut out = Vec::new();
        write_retryable_marker("dead-notice", &paste, &mut out).expect("the marker check writes");
        assert!(out.is_empty(), "an ambiguous paste is never retried");

        // The watchdog's other dead-seat record is no notice and stays silent.
        let refused: Result<crate::deliver::Delivered, crate::deliver::Failure> =
            Err(crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            });
        write_retryable_marker("dead-cleared", &refused, &mut out)
            .expect("an unrelated action stays silent");
        assert!(out.is_empty(), "an unrelated action carries no marker");
    }

    #[test]
    fn desk_claim_turns_carry_the_marker_only_for_a_proven_refusal_before_paste() {
        use crate::deliver::{Failure, Stage};
        let body = || "/m/body".to_owned();
        for action in [
            crate::watchdog::SWEEP_NUDGE_ACTION,
            crate::watchdog::DESK_TICK_ACTION,
            "slim-notice",
        ] {
            for (failure, expected) in [
                (
                    Failure::Abandoned {
                        held: DeferHeld::ComposerOccupied,
                    },
                    true,
                ),
                (
                    Failure::Refused {
                        body_file: body(),
                        stage: Stage::BeforeInput,
                    },
                    true,
                ),
                (Failure::Paste { body_file: body() }, false),
                (
                    Failure::Refused {
                        body_file: body(),
                        stage: Stage::Pasted,
                    },
                    false,
                ),
            ] {
                let mut out = Vec::new();
                write_retryable_marker(action, &Err(failure), &mut out).expect("marker output");
                let expected = if expected {
                    format!("{RETRYABLE_MARKER}\n")
                } else {
                    String::new()
                };
                assert_eq!(out, expected.as_bytes(), "{action}");
            }
        }
    }

    #[test]
    fn the_staged_marker_names_only_a_bare_overview_the_owner_may_have_to_submit() {
        use crate::deliver::Failure;
        let unconfirmed = |notice| Failure::Unconfirmed {
            body_file: "/m/body".to_owned(),
            framed: "body".to_owned(),
            notice,
        };
        for (action, notice, expected) in [
            (crate::watchdog::SWEEP_NUDGE_ACTION, false, true),
            (crate::watchdog::SWEEP_NUDGE_ACTION, true, false),
            (crate::watchdog::LIMIT_PROBE_ACTION, false, true),
            (crate::watchdog::LIMIT_PROBE_ACTION, true, false),
            ("send", false, false),
        ] {
            let mut out = Vec::new();
            write_retryable_marker(action, &Err(unconfirmed(notice)), &mut out)
                .expect("marker output");
            let expected = if expected {
                format!("{STAGED_MARKER}\n")
            } else {
                String::new()
            };
            assert_eq!(out, expected.as_bytes(), "{action} notice={notice}");
        }
    }

    #[test]
    fn orchwake_the_marker_requires_a_proven_refusal_before_paste() {
        use crate::deliver::{Failure, Stage};
        let body = || "/m/body".to_owned();
        for (failure, expected) in [
            (
                Failure::Abandoned {
                    held: DeferHeld::ComposerOccupied,
                },
                true,
            ),
            (
                Failure::NotComposed {
                    body_file: body(),
                    blocker: Some("login"),
                },
                true,
            ),
            (
                Failure::Refused {
                    body_file: body(),
                    stage: Stage::BeforeInput,
                },
                true,
            ),
            (
                Failure::Refused {
                    body_file: body(),
                    stage: Stage::Pasted,
                },
                false,
            ),
            (
                Failure::Refused {
                    body_file: body(),
                    stage: Stage::Entered,
                },
                false,
            ),
            (Failure::Paste { body_file: body() }, false),
            (
                Failure::Unconfirmed {
                    body_file: body(),
                    framed: "body".to_owned(),
                    notice: false,
                },
                false,
            ),
        ] {
            let mut out = Vec::new();
            write_retryable_marker(
                crate::watchdog::AUTO_RESEAT_NOTICE_ACTION,
                &Err(failure),
                &mut out,
            )
            .expect("marker output");
            let expected = if expected {
                format!("{RETRYABLE_MARKER}\n")
            } else {
                String::new()
            };
            assert_eq!(out, expected.as_bytes());
        }
    }

    #[test]
    fn argv_reads_as_the_helper_reads_it() {
        assert_eq!(parse(&[]), Err(Usage));
        assert_eq!(parse(&words(&["cl:lead"])), Err(Usage), "$# -lt 2");
        assert_eq!(
            parse(&words(&["cl:lead", "hello", "there"])),
            Ok(Parsed {
                cross_session: false,
                target: "cl:lead".into(),
                message: "hello there".into()
            })
        );
        assert_eq!(
            parse(&words(&["--cross-session", "@other:lead", "hello"])),
            Ok(Parsed {
                cross_session: true,
                target: "@other:lead".into(),
                message: "hello".into(),
            })
        );
    }

    #[test]
    fn the_request_id_is_the_first_bracketed_ae_or_review_id() {
        assert_eq!(extract_req_id("plain text"), None);
        assert_eq!(
            extract_req_id("[ae-20260827T093000Z-ab12cd34] the answer").as_deref(),
            Some("ae-20260827T093000Z-ab12cd34")
        );
        assert_eq!(
            extract_req_id("see [review-1] then [ae-2]").as_deref(),
            Some("review-1"),
            "leftmost match"
        );
        assert_eq!(
            extract_req_id("[x] [ae-2]").as_deref(),
            Some("ae-2"),
            "a bracket that is not an id is skipped"
        );
        assert_eq!(extract_req_id("[ae-]"), None, "one id character at least");
        assert_eq!(
            extract_req_id("[ae-1 ]"),
            None,
            "the class ends at the bracket"
        );
        assert_eq!(
            extract_req_id("[ae-a.b_c:d-e]").as_deref(),
            Some("ae-a.b_c:d-e")
        );
        assert_eq!(extract_req_id("[ae-ü]"), None, "ASCII class only");
    }

    #[test]
    fn the_actor_is_the_override_else_the_pane_else_human() {
        let none = Env::default();
        assert_eq!(actor(&none, "cl:lead"), "cl:lead");
        assert_eq!(actor(&none, ""), "human");
        let bridge = Env {
            sender_override: Some("telegram:42".into()),
            ..Env::default()
        };
        assert_eq!(actor(&bridge, "cl:lead"), "telegram:42");
        let empty = Env {
            sender_override: Some(String::new()),
            ..Env::default()
        };
        assert_eq!(
            actor(&empty, ""),
            "human",
            "an empty override is no override"
        );
    }

    #[test]
    fn chatlag_only_the_watchdogs_own_overview_turns_carry_a_key() {
        let env = |key: &str| Env {
            overview: Some(key.to_owned()),
            ..Env::default()
        };
        let key = "0123456789abcdef0123456789abcdef:ov-1";
        let carried = |actor, action, key: &str| {
            let fields = EventFields {
                actor,
                action,
                ..overview_turn()
            };
            super::carried_overview(&env(key), &fields).map(ToOwned::to_owned)
        };
        for action in ["sweep-nudge", "auto-reseat-notice"] {
            assert_eq!(carried("watchdog", action, key).as_deref(), Some(key));
            assert_eq!(carried("lead", action, key), None, "{action}");
            assert_eq!(carried("watchdog", action, "anything"), None, "{action}");
        }
        assert_eq!(carried("watchdog", "send", key), None);
        assert_eq!(
            super::carried_overview(&Env::default(), &overview_turn()),
            None
        );
        for (unconfirmed, summary) in [(true, "[unconfirmed] changed"), (false, "changed")] {
            let line =
                crate::tracked::overview_event_line(&overview_turn(), key, None, unconfirmed);
            let event = crate::events::Event::parse_line(line.trim_end()).expect("a row");
            assert_eq!(event.summary.as_deref(), Some(summary));
            assert_eq!(event.overview.as_deref(), Some(key));
            assert_eq!(event.reference.as_deref(), Some("launch-1"));
        }
    }

    fn overview_turn() -> EventFields<'static> {
        EventFields {
            ts: Timestamp::from_epoch(1),
            actor: "watchdog",
            action: "sweep-nudge",
            target: "orchestrator",
            reference: "launch-1",
            actor_slot: "",
            actor_session: "",
            target_slot: "",
            target_session: "",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "changed",
            body_file: "",
        }
    }

    #[test]
    fn the_fields_default_as_the_body_defaults_them() {
        let none = Env::default();
        assert_eq!(
            fields(&none, "[ae-1] two\nlines"),
            ("send".into(), "ae-1".into(), "[ae-1] two\nlines".into()),
            "action send, ref from the text, summary raw — the emitter renders it"
        );
        let cancel = Env {
            action: Some("cancel".into()),
            reference: Some("ae-9".into()),
            summary: Some("withdrawn".into()),
            ..Env::default()
        };
        assert_eq!(
            fields(&cancel, "[ae-1] text"),
            ("cancel".into(), "ae-9".into(), "withdrawn".into()),
            "explicit members win over the text"
        );
        let long = "x".repeat(250);
        assert_eq!(fields(&none, &long).2.len(), 250, "not capped here");
    }

    #[test]
    fn the_entry_gets_the_names_for_the_recovery_file_and_the_explicit_override_only() {
        let none = Env::default();
        assert_eq!(
            delivery_env(&none, "send", ""),
            vec![("_AE_EVENT_ACTION", "send")]
        );
        assert_eq!(
            delivery_env(&none, "send", "ae-1"),
            vec![("_AE_EVENT_ACTION", "send"), ("_AE_EVENT_REF", "ae-1")]
        );
        let bridge = Env {
            sender_override: Some("telegram:42".into()),
            ..Env::default()
        };
        assert_eq!(
            delivery_env(&bridge, "send", ""),
            vec![
                ("_AE_EVENT_ACTION", "send"),
                ("AE_SENDER_OVERRIDE", "telegram:42")
            ],
            "an explicit override rides to the envelope"
        );
        let empty = Env {
            sender_override: Some(String::new()),
            ..Env::default()
        };
        assert_eq!(
            delivery_env(&empty, "send", ""),
            vec![("_AE_EVENT_ACTION", "send")],
            "an empty one is not invented"
        );
    }

    #[test]
    fn the_summary_is_of_the_delivered_text() {
        let framed = "⟦ae:msg from cl:lead⟧\nhello\tthere";
        assert_eq!(
            delivered_summary(&Env::default(), framed),
            framed,
            "the framed text, raw — the emitter renders it for the action"
        );
        let explicit = Env {
            summary: Some("withdrawn".into()),
            ..Env::default()
        };
        assert_eq!(
            delivered_summary(&explicit, framed),
            "withdrawn",
            "an explicit summary is not overridden by the delivery"
        );
        let blank = Env {
            summary: Some(String::new()),
            ..Env::default()
        };
        assert_eq!(
            delivered_summary(&blank, framed),
            framed,
            "an EMPTY _AE_EVENT_SUMMARY is none, as the frozen default-expansion reads it"
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_unconfirmed_send_event_uses_the_framed_failure() {
        let dir = std::env::temp_dir().join(format!("ae-send-unconfirmed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let event = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "send",
            target: "worker",
            reference: "",
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "hello",
            body_file: "",
        };
        let body_file = dir.join("messages/send.body.txt").display().to_string();
        let mut err = Vec::new();
        let code = record_send_delivery(
            &dir,
            &event,
            Err(crate::deliver::Failure::Unconfirmed {
                body_file: body_file.clone(),
                framed: "⟦ae:msg from lead⟧\nhello".to_owned(),
                notice: false,
            }),
            &Env::default(),
            None,
            &mut err,
        )
        .expect("the pending send event is recorded");
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8(err).expect("the pending notice is utf-8"),
            "ae: send to worker recorded as unconfirmed; look at the pane first; re-send only if the text is not there.\n"
        );
        let event = std::fs::read_to_string(dir.join("events.jsonl")).expect("the event ledger");
        assert!(event.contains("\"summary\":\"[unconfirmed] ⟦ae:msg from lead⟧ hello\""));
        assert!(event.contains(&format!("\"body_file\":\"{body_file}\"")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_unproved_paste_is_recorded_apart_and_asks_for_no_resend() {
        let dir = std::env::temp_dir().join(format!("ae-send-unproved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let event = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "send",
            target: "worker",
            reference: "",
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "hello",
            body_file: "",
        };
        let body_file = dir.join("messages/send.body.txt").display().to_string();
        let mut err = Vec::new();
        let code = record_send_delivery(
            &dir,
            &event,
            Err(crate::deliver::Failure::Unproved {
                body_file: body_file.clone(),
                framed: "⟦ae:msg from lead⟧\nhello".to_owned(),
            }),
            &Env::default(),
            None,
            &mut err,
        )
        .expect("the pending send event is recorded");
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8(err).expect("the pending notice is utf-8"),
            "ae: send to worker recorded as unconfirmed; its composer is left to the owner.\n"
        );
        let event = std::fs::read_to_string(dir.join("events.jsonl")).expect("the event ledger");
        assert!(
            event.contains("\"summary\":\"[unconfirmed] [unproved] ⟦ae:msg from lead⟧ hello\"")
        );
        assert!(event.contains(&format!("\"body_file\":\"{body_file}\"")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn a_notice_send_stays_failed_and_is_journaled_as_not_delivered() {
        let dir = std::env::temp_dir().join(format!("ae-send-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let event = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "send",
            target: "worker",
            reference: "",
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "hello",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_send_delivery(
            &dir,
            &event,
            Err(crate::deliver::Failure::Unconfirmed {
                body_file: "/m/notice.txt".to_owned(),
                framed: "framed".to_owned(),
                notice: true,
            }),
            &Env::default(),
            None,
            &mut err,
        )
        .expect("the refusal is handled");
        assert_eq!(code, crate::state::EXIT_FAILED);
        assert!(err.is_empty());
        // Requirement: a notice nobody could prove on screen was never
        // submitted; the journal says so with the diagnostic action, not the
        // success one and not the pending `[unconfirmed]` shape.
        let journal =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal is journaled");
        assert!(
            journal.contains("\"action\":\"delivery-abandoned\"")
                && !journal.contains("\"action\":\"send\"")
                && !journal.contains("[unconfirmed]"),
            "{journal}"
        );
        assert!(
            journal.contains("refused: notice not proven on screen, nothing submitted (pointer may remain staged in the pane); hello"),
            "{journal}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_abandoned_send_records_the_diagnostic_and_stays_failed() {
        let dir = std::env::temp_dir().join(format!("ae-send-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the isolated state directory");
        let event = EventFields {
            ts: Timestamp::parse("2026-08-27T07:11:12Z").expect("the timestamp parses"),
            actor: "lead",
            action: "send",
            target: "worker",
            reference: "",
            actor_slot: "main",
            actor_session: "session",
            target_slot: "worker.0",
            target_session: "session",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: "hello",
            body_file: "",
        };
        let mut err = Vec::new();
        let code = record_send_delivery(
            &dir,
            &event,
            Err(crate::deliver::Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            }),
            &Env::default(),
            None,
            &mut err,
        )
        .expect("the refusal is handled");
        assert_eq!(code, crate::state::EXIT_FAILED);
        assert!(err.is_empty());
        let journal =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the refusal is journaled");
        assert!(
            journal.contains("\"action\":\"delivery-abandoned\""),
            "a distinct action, never the success one: {journal}"
        );
        assert!(
            journal.contains("refused: target stayed busy (composer occupied); hello"),
            "the operator line's clause, verbatim: {journal}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test owns its isolated event ledger"
    )]
    fn d7_first_draft_after_a_viewer_records_the_box_once() {
        let dir = std::env::temp_dir().join(format!("ae-owed-viewer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("isolated ledger");
        let event = EventFields::new(
            Timestamp::now(),
            crate::watchdog::WATCHDOG_ACTOR,
            "dead-notice",
            "lead",
            "child",
            "",
            "",
            "main",
            "",
            "worker died",
            "",
        );
        for held in [
            DeferHeld::Viewed,
            DeferHeld::Viewed,
            DeferHeld::OccupiedAndViewed,
            DeferHeld::ComposerOccupied,
            DeferHeld::Viewed,
        ] {
            let code = record_send_delivery(
                &dir,
                &event,
                Err(crate::deliver::Failure::Abandoned { held }),
                &Env::default(),
                None,
                &mut Vec::new(),
            )
            .expect("refusal recorded");
            assert_eq!(code, crate::state::EXIT_FAILED);
        }
        let rows = crate::watchdog::login::ledger(crate::store::open(&dir).events_source())
            .expect("refusal events");
        assert_eq!(rows.len(), 2);
        assert!(
            rows[1]
                .summary
                .as_deref()
                .is_some_and(|s| s.contains("composer occupied"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_envelope_names_the_verified_sender_and_never_guesses() {
        let bridge = Env {
            sender_override: Some("telegram:chat".into()),
            ..Env::default()
        };
        assert_eq!(envelope_sender(&bridge, "cl:lead"), "telegram:chat");
        assert_eq!(envelope_sender(&Env::default(), "cl:lead"), "cl:lead");
        assert_eq!(
            envelope_sender(&Env::default(), ""),
            "",
            "no pane, no override: the envelope has no claim to make, and deliver marks it unverified"
        );
        let empty_override = Env {
            sender_override: Some(String::new()),
            ..Env::default()
        };
        assert_eq!(
            envelope_sender(&empty_override, "cl:lead"),
            "cl:lead",
            "an EMPTY override is not an override — the frozen provenance reads it that way too"
        );
        assert_eq!(
            actor(&Env::default(), ""),
            "human",
            "the EVENT's blank is human; the envelope's is not — the asymmetry is the authority model"
        );
    }

    /// A proved seat's send takes none of the watchdog's private legs: with
    /// each leg's action word in its environment it is a plain send, here to
    /// an event-only sink that records its one row.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test reads its isolated event ledger"
    )]
    fn a_seat_send_takes_no_private_leg_whatever_its_action_word() {
        let words_of = super::Words {
            display: crate::tracked::ORCHESTRATOR_DISPLAY,
            caller_session: "orch",
            own_session: "orch",
        };
        for (n, action) in [
            crate::brief_retry::RETRY_ACTION,
            crate::autoreseat::ATTEMPT_ACTION,
            crate::session_notice::TRIGGER_ACTION,
        ]
        .into_iter()
        .enumerate()
        {
            let dir =
                std::env::temp_dir().join(format!("ae-send-seat-plain-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("the isolated state directory");
            let mut seat = crate::tracked::Dispatch {
                dir: dir.clone(),
                session: "orch".to_owned(),
                uuid: "11111111-2222-4333-8444-555555555555".to_owned(),
                slot: "main".to_owned(),
                pane: "%1".to_owned(),
                server: "/tmp/ae-sock".to_owned(),
                reference: format!("dispatch-plain-{n}"),
                verb: "send",
                target: String::new(),
                target_session: String::new(),
                target_uuid: String::new(),
                owner_input: None,
                requested: false,
            };
            let env = Env {
                action: Some(action.to_owned()),
                ..Env::default()
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = super::run_with_seat(
                &dir,
                &words(&["telegram:42", "the seat's plain words"]),
                &env,
                &words_of,
                Timestamp::parse("2026-11-20T10:00:00Z").expect("the timestamp parses"),
                std::time::Duration::ZERO,
                Some(&mut seat),
                &mut out,
                &mut err,
            )
            .expect("the send is handled");
            let ledger = std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default();
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(code, 0, "{action}: {}", String::from_utf8_lossy(&err));
            let rows: Vec<crate::events::Event> = ledger
                .lines()
                .filter_map(|line| crate::events::Event::parse_line(line).ok())
                .filter(|row| row.target.as_deref() == Some("telegram:42"))
                .collect();
            assert_eq!(rows.len(), 1, "{action}: {ledger}");
            assert_eq!(
                rows[0].actor,
                crate::tracked::ORCHESTRATOR_DISPLAY,
                "{action}"
            );
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a TEST building a linked messages dir and reading back what the store wrote"
    )]
    fn a_report_into_a_linked_messages_dir_records_nothing() {
        let dir = std::env::temp_dir().join(format!("ae-send-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let at = Timestamp::parse("2026-12-20T20:15:00Z").unwrap();
        let report = |text: &str| {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code =
                super::report(&dir, "lead", "main", text, at, 10, &mut out, &mut err).unwrap();
            (
                code,
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        };
        let events = || crate::store::open(&dir).complete_records();

        std::os::unix::fs::symlink(dir.join("real"), dir.join("messages")).unwrap();
        let (code, out, err) = report("linked");
        assert_eq!(code, crate::state::EXIT_FAILED, "{err}");
        assert_eq!(out, "");
        assert!(
            err.starts_with("ae: send to ae/orchestrator not recorded: refused "),
            "{err}"
        );
        assert!(events().is_empty(), "no row");
        assert_eq!(
            std::fs::read_dir(dir.join("real")).unwrap().count(),
            0,
            "no body"
        );

        std::fs::remove_file(dir.join("messages")).unwrap();
        let (code, out, err) = report("real");
        assert_eq!(code, 0, "{err}");
        assert_eq!(out, "send to ae/orchestrator: outcome: recorded\n");
        let rows =
            crate::events::EventLog::parse_bytes(&events(), crate::events::Cursor::default())
                .events;
        let rows = crate::tracked::report_rows(&rows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "report-20261220T201500Z-0000000a");
        let body = std::path::Path::new(rows[0].body_file.unwrap());
        assert_eq!(body.parent(), Some(dir.join("messages").as_path()));
        assert_eq!(std::fs::read_to_string(body).unwrap(), "real");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
