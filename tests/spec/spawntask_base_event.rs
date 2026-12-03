//! Frozen BASE event parser, copied from `src/l2_model/events.rs` at
//! `73cfc7734ba310fd64d1d171074cc7409a569123` (v2026.12.12): `Event::from_json`
//! at lines 506-588 and its helpers at 796-1050, minus the six LENIENT side
//! parses (`birth`, `origin`, `overview`, `login_source`, `wait_on`,
//! `quiet_until`): each reads fields this function already accepted and cannot
//! reject a record. Only module paths and the type name adapt.
//!
//! Why a copy: the slice adds a journal action, and an OLDER core must still
//! read a journal holding it. The current tree's parser is not the base one, so
//! the rollback proof parses the shipped record with these frozen bytes.

#![allow(
    dead_code,
    reason = "verbatim base extract; the acceptance test calls parse"
)]

use ae::events::EventError;
use ae::json::{self, Value};
use ae::time::Timestamp;

/// The base parser's decoded record: the fields `from_json` accepts, no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseEvent {
    pub ts: Timestamp,
    pub actor: String,
    pub action: String,
    pub target: Option<String>,
    pub reference: Option<String>,
    pub summary: Option<String>,
    pub unverifiable: Option<String>,
    pub relay_origin: Option<String>,
    pub owner_input: Option<String>,
    pub relay_mode: Option<String>,
    pub outcome: Option<String>,
    pub reason: Option<String>,
    pub actor_slot: BaseRoutingMember,
    pub actor_session: BaseRoutingMember,
    pub target_slot: BaseRoutingMember,
    pub target_session: BaseRoutingMember,
    pub actor_session_id: BaseRoutingMember,
    pub target_session_id: BaseRoutingMember,
    pub actor_launch_id: BaseRoutingMember,
    pub target_launch_id: BaseRoutingMember,
    pub cross_session: bool,
    pub target_server: Option<String>,
    pub target_pane: Option<String>,
    pub target_session_uuid: Option<String>,
    pub caller_server: Option<String>,
    pub caller_pane: Option<String>,
    pub caller_session_uuid: Option<String>,
    pub identity_gap: Option<String>,
    pub body_file: Option<String>,
}

/// One half of a routing key, exactly as the record carries it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BaseRoutingMember {
    #[default]
    Absent,
    Invalid,
    Value(String),
}

impl BaseRoutingMember {
    /// [`Event::from_json`]'s own routing-key read: a present non-string is a
    /// wrong type, an empty string is present-and-invalid.
    fn read(value: &Value, key: &'static str) -> Result<Self, EventError> {
        match value.get(key) {
            None => Ok(Self::Absent),
            Some(Value::Str(text)) if text.is_empty() => Ok(Self::Invalid),
            Some(Value::Str(text)) => Ok(Self::Value(text.clone())),
            Some(_) => Err(EventError::WrongType(key)),
        }
    }

    #[must_use]
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Value(text) => Some(text),
            Self::Absent | Self::Invalid => None,
        }
    }
}

/// Every key the base schema defined.
const KNOWN_KEYS: [&str; 29] = [
    "ts",
    "actor",
    "action",
    "target",
    "ref",
    "summary",
    "unverifiable",
    "relay_origin",
    "owner_input",
    "relay_mode",
    "outcome",
    "reason",
    "actor_slot",
    "actor_session",
    "target_slot",
    "target_session",
    "actor_session_id",
    "target_session_id",
    "cross_session",
    "target_server",
    "target_pane",
    "target_session_uuid",
    "caller_server",
    "caller_pane",
    "caller_session_uuid",
    "identity_gap",
    "body_file",
    "actor_launch_id",
    "target_launch_id",
];

/// Read one base record from a JSON line.
///
/// # Errors
///
/// Exactly the base parser's: not JSON, not an object, a missing required key,
/// an unreadable `ts`, a duplicated known key, or a known key of the wrong type.
pub fn parse(line: &str) -> Result<BaseEvent, EventError> {
    let value = json::parse(line).map_err(EventError::NotJson)?;
    from_json(&value)
}

fn from_json(value: &Value) -> Result<BaseEvent, EventError> {
    let Value::Obj(fields) = value else {
        return Err(EventError::NotAnObject);
    };
    reject_duplicate_known_keys(fields)?;
    let ts_text = required(value, "ts")?;
    let ts = Timestamp::parse(ts_text)
        .ok_or_else(|| EventError::UnreadableTimestamp(ts_text.to_owned()))?;
    Ok(BaseEvent {
        ts,
        actor: required(value, "actor")?.to_owned(),
        action: required(value, "action")?.to_owned(),
        target: optional(value, "target")?,
        reference: optional(value, "ref")?,
        summary: optional(value, "summary")?,
        unverifiable: match value.get("unverifiable") {
            None => None,
            Some(Value::Str(reason)) => Some(reason.clone()),
            Some(_) => return Err(EventError::WrongType("unverifiable")),
        },
        relay_origin: match value.get("relay_origin") {
            None => None,
            Some(Value::Str(origin)) => Some(origin.clone()),
            Some(_) => return Err(EventError::WrongType("relay_origin")),
        },
        owner_input: match value.get("owner_input") {
            None => None,
            Some(Value::Str(id)) => Some(id.clone()),
            Some(_) => return Err(EventError::WrongType("owner_input")),
        },
        relay_mode: match value.get("relay_mode") {
            None => None,
            Some(Value::Str(mode)) => Some(mode.clone()),
            Some(_) => return Err(EventError::WrongType("relay_mode")),
        },
        outcome: match value.get("outcome") {
            None => None,
            Some(Value::Str(outcome)) => Some(outcome.clone()),
            Some(_) => return Err(EventError::WrongType("outcome")),
        },
        reason: match value.get("reason") {
            None => None,
            Some(Value::Str(reason)) => Some(reason.clone()),
            Some(_) => return Err(EventError::WrongType("reason")),
        },
        actor_slot: BaseRoutingMember::read(value, "actor_slot")?,
        actor_session: BaseRoutingMember::read(value, "actor_session")?,
        target_slot: BaseRoutingMember::read(value, "target_slot")?,
        target_session: BaseRoutingMember::read(value, "target_session")?,
        actor_session_id: BaseRoutingMember::read(value, "actor_session_id")?,
        target_session_id: BaseRoutingMember::read(value, "target_session_id")?,
        actor_launch_id: BaseRoutingMember::read(value, "actor_launch_id")?,
        target_launch_id: BaseRoutingMember::read(value, "target_launch_id")?,
        cross_session: optional_bool(value, "cross_session")?,
        target_server: optional(value, "target_server")?,
        target_pane: optional(value, "target_pane")?,
        target_session_uuid: optional(value, "target_session_uuid")?,
        caller_server: optional(value, "caller_server")?,
        caller_pane: optional(value, "caller_pane")?,
        caller_session_uuid: optional(value, "caller_session_uuid")?,
        identity_gap: optional(value, "identity_gap")?,
        body_file: optional(value, "body_file")?,
    })
}

/// Refuse a record that names any KNOWN key twice.
fn reject_duplicate_known_keys(fields: &[(String, Value)]) -> Result<(), EventError> {
    for known in KNOWN_KEYS {
        if fields.iter().filter(|(key, _)| key == known).count() > 1 {
            return Err(EventError::DuplicateKey(known));
        }
    }
    Ok(())
}

fn required<'a>(value: &'a Value, key: &'static str) -> Result<&'a str, EventError> {
    match value.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text),
        None | Some(Value::Str(_)) => Err(EventError::MissingKey(key)),
        Some(_) => Err(EventError::WrongType(key)),
    }
}

fn optional(value: &Value, key: &'static str) -> Result<Option<String>, EventError> {
    match value.get(key) {
        None => Ok(None),
        Some(Value::Str(text)) if text.is_empty() => Ok(None),
        Some(Value::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(EventError::WrongType(key)),
    }
}

fn optional_bool(value: &Value, key: &'static str) -> Result<bool, EventError> {
    match value.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(EventError::WrongType(key)),
    }
}
